//! Window-level ownership, routing, and close policy for document sessions.
use super::*;
use std::path::Path;

impl DocumentSession {
    fn path(&self) -> Option<&Path> {
        self.viewer
            .document()
            .map(|doc| doc.path.as_path())
            .or(self.opening.as_deref())
    }

    fn park(&mut self) {
        self.viewer.park();
        self.last_wanted = None;
        self.sidebar.stop_scroll();
        self.organizer.clamp(self.viewer.page_count());
        self.view_transition = None;
        self.edit_animation = None;
        self.pending_edit_animation = None;
        if !self.external_drop.importing {
            self.external_drop = Default::default();
        }
    }
}

impl App {
    pub(crate) fn active_tab_id(&self) -> Option<u64> {
        (self.current.id != 0).then_some(self.current.id)
    }

    fn session(&self, id: u64) -> Option<&DocumentSession> {
        if self.current.id == id {
            Some(&self.current)
        } else {
            self.parked.get(&id)
        }
    }

    pub(crate) fn tab_items(&self) -> Vec<TabItem> {
        self.tab_order
            .iter()
            .filter_map(|&id| {
                let session = self.session(id)?;
                Some(TabItem {
                    id,
                    path: session.path()?.to_owned(),
                    dirty: session.edits.dirty(),
                    loading: session.opening.is_some(),
                    active: self.current.id == id,
                })
            })
            .collect()
    }

    pub(super) fn reveal_tab(&self) -> Task<Message> {
        if !self.documents_open {
            return Task::none();
        }
        self.tab_order
            .iter()
            .position(|&id| id == self.current.id)
            .map_or_else(Task::none, ui::document_tabs::reveal)
    }

    /// Run a document-local callback against its owner, without changing the
    /// displayed tab, activating rendering, or rebuilding the widget tree. The
    /// window-level continuation (if any) is processed *after* the owner returns.
    pub(super) fn with_session(
        &mut self,
        id: u64,
        run: impl FnOnce(&mut Self) -> Task<Message>,
    ) -> Task<Message> {
        if self.current.id == id {
            return run(self);
        }
        let Some(target) = self.parked.remove(&id) else {
            return Task::none();
        };
        let visible = std::mem::replace(&mut self.current, target);
        let visible_id = visible.id;
        self.parked.insert(visible_id, visible);
        let task = run(self);
        let visible = self.parked.remove(&visible_id).expect("visible session");
        let target = std::mem::replace(&mut self.current, visible);
        self.parked.insert(id, target);
        task
    }

    fn fresh_session(&self, id: u64) -> DocumentSession {
        let mut tab = DocumentSession::new(id, self.workspace.for_tab(id));
        tab.viewer.set_viewport(self.current.viewer.viewport());
        tab.viewer
            .set_scale_factor(self.current.viewer.scale_factor());
        tab.sidebar.height = self.current.sidebar.height;
        tab.sidebar.open = true;
        tab.motion.sidebar = crate::motion::Spring::new(1.0);
        tab
    }

    fn activate(&mut self, id: u64) {
        if self.current.id == id {
            return;
        }
        let Some(mut next) = self.parked.remove(&id) else {
            return;
        };
        next.viewer
            .set_scale_factor(self.current.viewer.scale_factor());
        let mut previous = std::mem::replace(&mut self.current, next);
        if previous.id != 0 {
            previous.park();
            self.parked.insert(previous.id, previous);
        }
        self.workspace.activate_tab(id);
        self.current.last_wanted = None;
        self.sidebar_width_preview = None;
        self.dismiss_menus();
        self.toolbar_hover_control = None;
        let viewport = if self.immersive {
            self.window_size
        } else {
            ui::page_view_size(self, self.window_size)
        };
        self.current.viewer.set_viewport(viewport);
    }

    pub(super) fn select_tab(&mut self, id: u64) -> Task<Message> {
        if self.dialog.is_some() || self.leave_action.is_some() {
            return Task::none();
        }
        self.dismiss_menus();
        self.activate(id);
        self.sidebar.outline_scroll_task()
    }

    pub(super) fn cycle_tabs(&mut self, reverse: bool) -> Task<Message> {
        let Some(index) = self.tab_order.iter().position(|id| *id == self.current.id) else {
            return Task::none();
        };
        let count = self.tab_order.len();
        self.select_tab(self.tab_order[(index + if reverse { count - 1 } else { 1 }) % count])
    }

    fn owner_of_path(&self, path: &Path) -> Option<u64> {
        let key = path_key(path);
        self.tab_order.iter().copied().find(|&id| {
            self.session(id).is_some_and(|s| {
                s.path()
                    .into_iter()
                    .chain(s.destination.as_deref())
                    .any(|p| path_key(p) == key)
            })
        })
    }

    pub(super) fn output_available(&mut self, path: &Path, allow_own: bool) -> bool {
        if self
            .owner_of_path(path)
            .is_some_and(|id| !allow_own || id != self.current.id)
        {
            self.notify("此文件已打开或正在写入，请选择其他路径。", Tone::Error);
            false
        } else {
            true
        }
    }

    pub(super) fn open_files(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        // Leave the most recently added PDF visible even when the selection
        // also contains a file that was already open. A duplicate-only request
        // simply switches to its last entry.
        let mut focus = paths.len().saturating_sub(1);
        let mut seen = std::collections::HashSet::new();
        for (index, path) in paths.iter().enumerate() {
            if seen.insert(path_key(path)) && self.owner_of_path(path).is_none() {
                focus = index;
            }
        }
        self.open_group(paths, focus)
    }

    pub(super) fn open_group(&mut self, paths: Vec<PathBuf>, focus: usize) -> Task<Message> {
        if self.dialog.is_some() || self.leave_action.is_some() {
            return Task::none();
        }
        for (i, path) in paths.into_iter().enumerate() {
            if let Some(id) = self.owner_of_path(&path) {
                if i == focus {
                    self.activate(id);
                }
                continue;
            }
            let id = self.next_tab;
            self.next_tab += 1;
            self.tab_order.push(id);
            if self.current.id == 0 {
                // Keep the precomputed startup viewport and command-line options.
                self.current.id = id;
                self.current.engine = self.workspace.for_tab(id);
                self.workspace.activate_tab(id);
            } else {
                let mut new = self.fresh_session(id);
                new.opener = self.active_tab_id();
                new.viewer.park();
                self.parked.insert(id, new);
                if i == focus {
                    self.activate(id);
                }
            }
            let active = self.current.id == id;
            let _ = self.with_session(id, |app| {
                app.current.opening = Some(path.clone());
                app.current.engine.open(path, active.then(|| app.plan()));
                Task::none()
            });
        }
        self.dismiss_menus();
        self.sidebar.outline_scroll_task()
    }

    fn remove_tab(&mut self, id: u64) -> Task<Message> {
        let Some(index) = self.tab_order.iter().position(|&tab| tab == id) else {
            return Task::none();
        };
        let _ = self.with_session(id, |app| {
            app.save_reading();
            Task::none()
        });
        self.tab_order.remove(index);
        if self.current.id == id {
            if let Some(&next) = self.tab_order.get(index).or_else(|| self.tab_order.last()) {
                self.activate(next);
            } else {
                self.current = self.fresh_session(0);
                self.workspace.activate_tab(0);
                self.sidebar_width_preview = None;
                self.immersive = false;
            }
        }
        self.parked.remove(&id);
        self.workspace.close_tab(id);
        self.dismiss_menus();
        self.sidebar.outline_scroll_task()
    }

    pub(super) fn request_close(&mut self, id: u64) -> Task<Message> {
        if self.dialog.is_some() || self.leave_action.is_some() {
            return Task::none();
        }
        let Some(session) = self.session(id) else {
            return Task::none();
        };
        if session.document_busy {
            self.notify("请等待该文档的操作完成后再关闭。", Tone::Info);
            return Task::none();
        }
        if session.edits.dirty() {
            self.prompt_leave(LeaveAction::Tab(id));
            return Task::none();
        }
        self.remove_tab(id)
    }

    pub(super) fn request_exit(&mut self) -> Task<Message> {
        if self.leave_action.is_some() {
            return Task::none();
        }
        if self
            .tab_order
            .iter()
            .any(|&id| self.session(id).is_some_and(|s| s.document_busy))
        {
            self.notify("仍有文档正在处理，请等待完成后再退出。", Tone::Info);
            return Task::none();
        }
        self.exit_approved = Some(vec![]);
        self.continue_exit()
    }

    fn continue_exit(&mut self) -> Task<Message> {
        let Some(approved) = &self.exit_approved else {
            return Task::none();
        };
        if let Some(&id) = self.tab_order.iter().find(|id| {
            !approved.contains(id) && self.session(**id).is_some_and(|s| s.edits.dirty())
        }) {
            self.prompt_leave(LeaveAction::WindowTab(id));
            return Task::none();
        }
        for id in self.tab_order.clone() {
            let _ = self.with_session(id, |app| {
                app.save_reading();
                Task::none()
            });
        }
        window::oldest()
            .and_then(window::close::<Message>)
            .discard()
    }

    fn prompt_leave(&mut self, action: LeaveAction) {
        self.dismiss_menus();
        self.current.dialog_serial += 1;
        self.current.dialog = Some(dialog::State::new(dialog::Kind::Leave));
        self.current.dialog_motion = Tween::new(1.0);
        self.leave_action = Some(action);
    }

    pub(crate) fn leave_document_path(&self) -> Option<&Path> {
        self.session(self.leave_action.as_ref()?.tab_id())?.path()
    }

    pub(super) fn confirm_close(&mut self, choice: LeaveChoice) -> Task<Message> {
        let Some(action) = self.leave_action.clone() else {
            return Task::none();
        };
        if self.leave_after_save {
            return Task::none();
        }
        match choice {
            LeaveChoice::Discard => self.finish_leave(action),
            LeaveChoice::Save => {
                self.leave_after_save = true;
                self.with_session(action.tab_id(), |app| app.handle(Message::Save))
            }
        }
    }

    fn finish_leave(&mut self, action: LeaveAction) -> Task<Message> {
        self.leave_action = None;
        self.leave_after_save = false;
        self.current.dialog = None;
        self.current.dialog_motion = Tween::new(0.0);
        match action {
            LeaveAction::Tab(id) => self.remove_tab(id),
            LeaveAction::WindowTab(id) => {
                if let Some(approved) = &mut self.exit_approved {
                    approved.push(id);
                }
                self.continue_exit()
            }
        }
    }

    pub(super) fn dispatch_event(&mut self, id: u64, event: engine::Event) -> Task<Message> {
        if self.session(id).is_none() {
            return Task::none();
        }
        if let engine::Event::OpenFailed { path, error } = event {
            if self.current.id == id
                && let Some(previous) = self.current.opener
            {
                self.activate(previous);
            }
            let task = self.remove_tab(id);
            self.notify(format!("无法打开 {}。{error}", path.display()), Tone::Error);
            return task;
        }
        let saved = matches!(event, engine::Event::Saved { .. });
        let failed = matches!(
            event,
            engine::Event::JobFailed {
                kind: JobKind::Save,
                ..
            }
        );
        let finished = matches!(
            event,
            engine::Event::JobFailed { .. }
                | engine::Event::Saved { .. }
                | engine::Event::Compacted { .. }
                | engine::Event::Exported(_)
                | engine::Event::Extracted { .. }
        );
        let task = self.with_session(id, |app| {
            if finished {
                app.current.destination = None;
            }
            app.engine_event(event)
        });
        if self.leave_after_save
            && let Some(action) = self.leave_action.clone().filter(|a| a.tab_id() == id)
        {
            if saved {
                return Task::batch([task, self.finish_leave(action)]);
            }
            if failed {
                let error = self.session(id).and_then(|s| s.toast.clone());
                self.leave_action = None;
                self.leave_after_save = false;
                self.exit_approved = None;
                self.current.dialog = None;
                self.current.toast = error;
            }
        }
        task
    }
}

impl LeaveAction {
    pub(super) fn tab_id(&self) -> u64 {
        match *self {
            Self::Tab(id) | Self::WindowTab(id) => id,
        }
    }
}

/// Canonicalize existing files (including aliases); a new output may only have
/// an existing parent. Windows paths normally compare case-insensitively.
fn path_key(path: &Path) -> PathBuf {
    let key = path.canonicalize().unwrap_or_else(|_| {
        path.parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map_or_else(|| path.to_owned(), |(dir, name)| dir.join(name))
    });
    #[cfg(windows)]
    if let Some(s) = key.to_str() {
        return PathBuf::from(s.to_lowercase());
    }
    key
}
