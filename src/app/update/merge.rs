//! Window-local merge workflow. Keep tab IDs stable through list reordering.
use super::super::*;
use crate::ui::dialog::merge::{self, Entry, Message as Merge};

impl App {
    fn pdf_tabs(&self) -> impl Iterator<Item = (&tabs::TabSlot, &std::path::Path)> {
        self.tab_slots.iter().filter_map(|slot| {
            let path = self
                .tab
                .get(slot.id)
                .and_then(|tab| tab.viewer.document())
                .map(|doc| doc.suggested_path())
                .or_else(|| slot.effective_path(&self.tab))?;
            (!slot.closing && crate::formats::is_pdf(path)).then_some((slot, path))
        })
    }

    pub(crate) fn can_merge_documents(&self) -> bool {
        self.pdf_tabs().nth(1).is_some()
    }

    pub(super) fn show_merge_dialog(&mut self) {
        self.close_more_menu();
        if self.tab_transition_blocked() || self.dialog.is_some() {
            return;
        }
        if !self.can_merge_documents() {
            self.notify(
                self.language.pick(
                    "请先在当前窗口打开至少两个 PDF。",
                    "Open at least two PDFs in this window first.",
                ),
                Tone::Info,
            );
            return;
        }
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let entries = self
            .pdf_tabs()
            .map(|(slot, path)| {
                let session = self.tab.get(slot.id);
                Entry {
                    id: slot.id,
                    path: path.to_owned(),
                    untitled: session
                        .and_then(|tab| tab.viewer.document())
                        .is_some_and(|doc| doc.untitled()),
                    pages: session.map(|tab| tab.viewer.page_count()),
                    dirty: session.is_some_and(tabs::TabSession::is_dirty),
                    selected: true,
                }
            })
            .collect();
        self.show_dialog(dialog::Kind::Merge);
        if let Some(dialog) = &mut self.dialog {
            dialog.merge = Some(merge::State {
                entries,
                ..Default::default()
            });
        }
    }

    fn merge_input(&self, entry: &Entry) -> Result<engine::merge::Input, String> {
        let changed = self.language.pick(
            "标签页已更改，请重新打开合并窗口。",
            "A tab changed. Reopen Merge Documents.",
        );
        self.live_tab_index(entry.id).ok_or(changed)?;
        if !self
            .pdf_tabs()
            .any(|(slot, path)| slot.id == entry.id && path == entry.path)
        {
            return Err(changed.into());
        }
        let live = if let Some(tab) = self.tab.get(entry.id) {
            let doc = tab.viewer.document().ok_or(changed)?;
            if tab.opening.is_some() || tab.pending_edit.is_some() || tab.pending_job.is_some() {
                return Err(changed.into());
            }
            Some((tab.engine.clone(), doc.id, tab.annotation_snapshot()))
        } else {
            None
        };
        Ok(engine::merge::Input {
            path: entry.path.clone(),
            live,
        })
    }

    pub(super) fn handle_merge(&mut self, message: Merge) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let lang = self.language;
        let Some(state) = self.dialog.as_mut().and_then(|d| d.merge.as_mut()) else {
            return Task::none();
        };
        if self.dialog_motion.to == 0.0 {
            return Task::none();
        }
        match message {
            Merge::Combine if !state.busy() && state.selected().count() >= 2 => {
                state.error = None;
                return self.start_merge();
            }
            Merge::Progress(id, count) if id == serial && state.cancel.is_some() => {
                state.done = count
            }
            Merge::Finished(id, result) if id == serial && state.cancel.is_some() => {
                let Some(result) = result.take() else {
                    return Task::none();
                };
                let cancelled = state.cancel.take().unwrap().load(Ordering::Acquire);
                if cancelled {
                    self.dialog_close();
                    return Task::none();
                }
                match result {
                    Ok(merged) => {
                        let pages = merged.pages;
                        let task = self.open_merged_tab(merged);
                        self.notify(
                            match lang {
                                Language::Zh => format!("合并完成，共 {pages} 页"),
                                Language::En => format!("Merged {pages} pages"),
                            },
                            Tone::Info,
                        );
                        return task;
                    }
                    Err(error) => state.error = Some(error),
                }
            }
            option @ (Merge::Toggle(_) | Merge::Move(..) | Merge::All(_)) => state.change(option),
            _ => {}
        }
        Task::none()
    }

    fn start_merge(&mut self) -> Task<Message> {
        let serial = self.jobs.dialog_serial;
        let Some(state) = self.dialog.as_ref().and_then(|d| d.merge.as_ref()) else {
            return Task::none();
        };
        let inputs = state
            .selected()
            .map(|entry| self.merge_input(entry))
            .collect::<Result<Vec<_>, _>>();
        let state = self.dialog.as_mut().unwrap().merge.as_mut().unwrap();
        let inputs = match inputs {
            Ok(inputs) => inputs,
            Err(error) => {
                state.error = Some(error);
                return Task::none();
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        state.cancel = Some(cancel.clone());
        state.done = 0;
        let (sender, receiver) = mpsc::unbounded();
        let job = std::thread::Builder::new()
            .name("pdf-merge".into())
            .spawn(move || {
                let result = engine::merge::combine(inputs, &cancel, |done| {
                    let _ = sender.unbounded_send(Merge::Progress(serial, done));
                });
                let _ = sender.unbounded_send(Merge::Finished(serial, Once::new(result)));
            });
        if let Err(error) = job {
            state.cancel = None;
            state.error = Some(error.to_string());
            return Task::none();
        }
        Task::run(receiver, merge::event)
    }
}
