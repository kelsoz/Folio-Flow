//! Owns native windows and the process-wide session directory.
//!
//! A live session is checked out into exactly one window so the current view
//! can read it. This directory is the ownership authority: worker wakes follow
//! the session, and a transfer keeps the same `TabId`, engine, and queued
//! results when the originating window later closes.
use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);
/// Fixed logical offset from the top-left of a newly detached window so the
/// cursor lands near the top-left document title / tab area on release.
const DETACH_TITLE_OFFSET_X: f32 = 120.0;
const DETACH_TITLE_OFFSET_Y: f32 = 22.0;

#[derive(Debug, Clone)]
enum HostMessage {
    Window(window::Id, Message),
    Opened(window::Id, Result<window::Id, window::OpenError>),
    /// A session worker or print task queued events. The owner is resolved now.
    SessionsReady,
    /// One window reports whether the screen cursor is over it during a tear-off.
    DetachHit {
        origin: window::Id,
        tab: tabs::TabId,
        window: window::Id,
        over: bool,
    },
    /// One sibling window reports whether the screen cursor is over it when a page drag commits.
    PageDragHit {
        window: window::Id,
        point: Option<Point>,
    },
    /// A native window call finished and has nothing else to route.
    Idle,
}

struct SessionLocation {
    window: window::Id,
    /// Copied from the session at each directory sync. A drag-out commits only
    /// when this still matches the generation captured at the start.
    load_generation: u64,
}

#[derive(Default)]
struct SessionDirectory {
    locations: HashMap<tabs::TabId, SessionLocation>,
}

enum QueuedOpen {
    File {
        origin: window::Id,
        path: PathBuf,
    },
    Transfer {
        origin: window::Id,
        tab: tabs::TabId,
        generation: u64,
    },
}

enum OpenKind {
    File,
    Transfer { tab: tabs::TabId, generation: u64 },
}

struct OpeningWindow {
    id: window::Id,
    origin: window::Id,
    kind: OpenKind,
    options: Options,
    started: Instant,
}

struct PendingTransfer {
    window: window::Id,
    origin: window::Id,
    tab: tabs::TabId,
    generation: u64,
    started: Instant,
}

struct PendingHit {
    origin: window::Id,
    tab: tabs::TabId,
    /// Another window the cursor is actually over. The iced point stays inside
    /// the source window, so this comes from the screen cursor.
    target: Option<window::Id>,
    on_source: bool,
    merge_only: bool,
    waiting: usize,
}

struct PendingPageDrop {
    origin: window::Id,
    source: u32,
    slot: u32,
    clone: bool,
    zone: file_drop::Zone,
    pages: Vec<u32>,
    target: Option<(window::Id, Point)>,
    waiting: usize,
}

struct WindowHost {
    windows: HashMap<window::Id, App>,
    settings: window::Settings,
    opening: Option<OpeningWindow>,
    queued: VecDeque<QueuedOpen>,
    /// Window ids whose open was cancelled before the native result arrived.
    cancelled: HashSet<window::Id>,
    /// Empty window waiting for its first size event before a tab moves in.
    pending_transfer: Option<PendingTransfer>,
    /// Tear-off waiting for fresh screen positions before it picks a window.
    pending_hit: Option<PendingHit>,
    /// Page drag release waiting for sibling window hit-tests.
    pending_page_drop: Option<PendingPageDrop>,
    sessions: SessionDirectory,
    engine_waker: mpsc::UnboundedSender<()>,
}

impl WindowHost {
    fn boot(mut options: Options, settings: window::Settings) -> (Self, Task<HostMessage>) {
        let (id, opened) = window::open(settings.clone());
        let mut queued = VecDeque::new();
        if cfg!(windows)
            && options.file.is_some()
            && !options.demo_tabs
            && !options.print
            && options.screenshot.is_none()
            && options.scroll_test.is_none()
            && !crate::preferences::load_open_in_tabs()
        {
            queued.extend(
                options
                    .extra_files
                    .drain(..)
                    .map(|path| QueuedOpen::File { origin: id, path }),
            );
        }
        let (engine_waker, woken) = mpsc::unbounded();
        let (app, boot) = App::boot_window(options, id, true, engine_waker.clone(), Task::none());
        let mut host = Self {
            windows: HashMap::from([(id, app)]),
            settings,
            opening: None,
            queued,
            cancelled: HashSet::new(),
            pending_transfer: None,
            pending_hit: None,
            pending_page_drop: None,
            sessions: SessionDirectory::default(),
            engine_waker,
        };
        host.sync_directory(id);
        (
            host,
            Task::batch([
                opened.then({
                    let mut boot = Some(boot);
                    move |id| {
                        Task::batch([
                            Self::ready(id),
                            boot.take()
                                .unwrap_or_else(Task::none)
                                .map(move |message| HostMessage::Window(id, message)),
                            Task::done(HostMessage::Opened(id, Ok(id))),
                        ])
                    }
                }),
                Task::stream(woken.map(|()| HostMessage::SessionsReady)),
            ]),
        )
    }

    fn ready(id: window::Id) -> Task<HostMessage> {
        window::size(id).map(move |size| HostMessage::Window(id, Message::WindowSize(size)))
    }

    fn open_next(&mut self) -> Task<HostMessage> {
        if self.opening.is_some() {
            return Task::none();
        }
        while let Some(request) = self.queued.pop_front() {
            let (origin, kind, options) = match request {
                QueuedOpen::File { origin, path } => {
                    let Some(app) = self.windows.get(&origin) else {
                        continue;
                    };
                    if self
                        .windows
                        .values()
                        .any(|window| window.find_tab_by_path(&path).is_some())
                    {
                        continue;
                    }
                    let options = Options {
                        file: Some(path),
                        chrome: app.options.chrome,
                        light: app.options.light,
                        new_window: true,
                        ..Options::default()
                    };
                    (origin, OpenKind::File, options)
                }
                QueuedOpen::Transfer {
                    origin,
                    tab,
                    generation,
                } => {
                    let Some(app) = self.windows.get(&origin) else {
                        continue;
                    };
                    if !app
                        .tab_slots
                        .iter()
                        .any(|slot| slot.id == tab && !slot.closing)
                    {
                        continue;
                    }
                    let options = Options {
                        chrome: app.options.chrome,
                        light: app.options.light,
                        new_window: true,
                        ..Options::default()
                    };
                    (origin, OpenKind::Transfer { tab, generation }, options)
                }
            };
            let mut open_settings = self.settings.clone();
            if matches!(kind, OpenKind::Transfer { .. })
                && let Some(cursor) = screen_cursor_logical_position()
            {
                open_settings.position = window::Position::Specific(Point::new(
                    (cursor.x - DETACH_TITLE_OFFSET_X).max(0.0),
                    (cursor.y - DETACH_TITLE_OFFSET_Y).max(0.0),
                ));
            }
            let (id, open) = window::try_open(open_settings);
            self.opening = Some(OpeningWindow {
                id,
                origin,
                kind,
                options,
                started: Instant::now(),
            });
            return open.map(move |result| HostMessage::Opened(id, result));
        }
        Task::none()
    }

    fn update(&mut self, message: HostMessage) -> Task<HostMessage> {
        match message {
            HostMessage::Opened(id, Ok(opened))
                if id == opened && self.windows.contains_key(&id) =>
            {
                self.open_next()
            }
            HostMessage::Opened(id, result) => {
                if self.cancelled.remove(&id) {
                    return match result {
                        Ok(opened) => window::close(opened),
                        Err(_) => Task::none(),
                    };
                }
                let task = self.finish_opening(id, result);
                Task::batch([task, self.expire_transfers()])
            }
            HostMessage::Window(id, Message::OpenHostedWindow(path)) => {
                self.queued.push_back(QueuedOpen::File { origin: id, path });
                self.open_next()
            }
            HostMessage::Window(id, Message::DetachTab { tab, at }) => {
                self.begin_or_drop(id, tab, at, false)
            }
            HostMessage::Window(id, Message::DropSingleTab { tab, to }) => {
                if let Some(to) = to {
                    self.move_single_tab_now(id, tab, to)
                } else {
                    self.begin_or_drop(id, tab, None, true)
                }
            }
            HostMessage::Window(id, Message::MoveTab { tab, to }) => self.move_tab_now(id, tab, to),
            HostMessage::Window(id, Message::MergeAllWindows) => self.merge_all_windows(id),
            HostMessage::Window(id, Message::MenuCommand(command)) => {
                let Some(target) = self.menu_target(id) else {
                    return Task::none();
                };
                if command == macos_menu::MenuCommand::MergeAllWindows {
                    return self.merge_all_windows(target);
                }
                let task = self
                    .windows
                    .get_mut(&target)
                    .map_or_else(Task::none, |app| {
                        app.update(Message::MenuCommand(command))
                            .map(move |message| HostMessage::Window(target, message))
                    });
                self.sync_directory(target);
                Task::batch([task, self.expire_transfers()])
            }
            HostMessage::DetachHit {
                origin,
                tab,
                window,
                over,
            } => self.collect_detach_hit(origin, tab, window, over),
            HostMessage::Window(id, Message::CloseHostedWindow) => self.close(id),
            HostMessage::Window(
                origin,
                Message::PageDragCommit {
                    source,
                    slot,
                    clone,
                    zone,
                    pages,
                },
            ) => {
                let siblings: Vec<window::Id> = self
                    .windows
                    .keys()
                    .copied()
                    .filter(|&id| id != origin)
                    .collect();
                if siblings.is_empty() {
                    if let Some(src) = self.windows.get_mut(&origin) {
                        src.commit_local_page_drag(source, slot, clone, zone);
                    }
                    return Task::none();
                }
                self.pending_page_drop = Some(PendingPageDrop {
                    origin,
                    source,
                    slot,
                    clone,
                    zone,
                    pages,
                    target: None,
                    waiting: siblings.len(),
                });
                Task::batch(siblings.into_iter().map(|window| {
                    super::cursor_if_over_window_task(window)
                        .map(move |point| HostMessage::PageDragHit { window, point })
                }))
            }
            HostMessage::PageDragHit { window, point } => {
                let Some(pending) = self.pending_page_drop.as_mut() else {
                    return Task::none();
                };
                if let Some(pt) = point
                    && pending.target.is_none()
                {
                    pending.target = Some((window, pt));
                }
                pending.waiting = pending.waiting.saturating_sub(1);
                if pending.waiting > 0 {
                    return Task::none();
                }
                let pending = self.pending_page_drop.take().unwrap();
                if let Some((target, pt)) = pending.target {
                    if let Some(dest) = self.windows.get_mut(&target) {
                        dest.external_drop = file_drop::State::default();
                        dest.sidebar_animating = true;
                        dest.organizer_animating = true;
                    }
                    if let Some(src) = self.windows.get_mut(&pending.origin) {
                        src.tab.order = src.tab.edits.current().order.clone();
                        src.clone_drag_slot = None;
                        src.sidebar_animating = true;
                        src.organizer_animating = true;
                        src.start_cross_window_page_copy(pending.pages, target, Some(pt));
                    }
                } else {
                    for (&id, app) in &mut self.windows {
                        if id != pending.origin && app.external_drop.target.is_some() {
                            app.external_drop = file_drop::State::default();
                            app.sidebar_animating = true;
                            app.organizer_animating = true;
                        }
                    }
                    if let Some(src) = self.windows.get_mut(&pending.origin) {
                        src.commit_local_page_drag(
                            pending.source,
                            pending.slot,
                            pending.clone,
                            pending.zone,
                        );
                    }
                }
                Task::none()
            }
            HostMessage::SessionsReady => self.deliver_engine_wake(),
            HostMessage::Idle => Task::none(),
            HostMessage::Window(id, message) => {
                #[cfg(windows)]
                if self.local_scroll_redraw(id, &message) {
                    iced_winit::limit_redraw_to(id);
                }
                let ready = matches!(
                    &message,
                    Message::WindowSize(size) if !iced_winit::folio_transient_window_size(*size)
                );
                let advanced_changed = matches!(
                    &message,
                    Message::ToggleHighZoom
                        | Message::SetFontRendering(_)
                        | Message::ToggleScrollInertia
                        | Message::TogglePageNightMode
                        | Message::ToggleVrrCompat
                        | Message::TogglePortableMode
                );
                let task = self.windows.get_mut(&id).map_or_else(Task::none, |app| {
                    app.update(message)
                        .map(move |message| HostMessage::Window(id, message))
                });
                let advanced = if advanced_changed
                    && let Some((hidden, portable)) = self
                        .windows
                        .get(&id)
                        .map(|app| (app.hidden, app.portable_mode_requested))
                {
                    Task::batch(self.windows.iter_mut().filter_map(|(&other, app)| {
                        (other != id).then(|| {
                            app.sync_advanced_preferences(hidden, portable)
                                .map(move |message| HostMessage::Window(other, message))
                        })
                    }))
                } else {
                    Task::none()
                };
                self.sync_directory(id);
                let commit = if ready {
                    self.commit_transfer(id)
                } else {
                    Task::none()
                };
                Task::batch([task, commit, self.expire_transfers(), advanced])
            }
        }
    }

    #[cfg(windows)]
    fn local_scroll_redraw(&self, id: window::Id, message: &Message) -> bool {
        self.opening.is_none()
            && self.pending_transfer.is_none()
            && self.windows.contains_key(&id)
            && matches!(
                message,
                Message::Animate(_)
                    | Message::Viewer(
                        Interaction::Scrolled { .. } | Interaction::TrackpadScrolled { .. }
                    )
            )
    }

    /// Delivers queued worker and print results to the window that currently
    /// holds the pending session, not the window that originally spawned it.
    fn deliver_engine_wake(&mut self) -> Task<HostMessage> {
        let drops = super::page_clipboard::take_ready_drops();
        #[cfg(windows)]
        let no_cross_window_drops = drops.is_empty();
        for drop in drops {
            if let Some(app) = self.windows.get_mut(&drop.target) {
                match drop.pdf {
                    Ok(bytes) => app.import_dropped_pdf_bytes(bytes, drop.point),
                    Err(error) => app.notify(app.language.cannot_edit(&error), Tone::Error),
                }
            }
        }
        let pending: Vec<window::Id> = self
            .windows
            .iter()
            .filter(|(_, app)| app.has_pending_engine_events())
            .map(|(&id, _)| id)
            .collect();
        #[cfg(windows)]
        if no_cross_window_drops && let [id] = pending.as_slice() {
            iced_winit::limit_redraw_to(*id);
        }
        let mut tasks = Vec::new();
        for id in pending {
            if let Some(app) = self.windows.get_mut(&id) {
                let task = app.update(Message::Engine);
                tasks.push(task.map(move |message| HostMessage::Window(id, message)));
            }
            self.sync_directory(id);
        }
        Task::batch(tasks)
    }

    /// Moves one tab to `to` in a single ownership update.
    ///
    /// The `TabId`, engine, edits, and already queued engine events stay with a
    /// loaded session. The destination selects it and drains those events. If
    /// `to` is not an open window, the source tab stays where it is.
    fn transfer_tab(&mut self, tab: tabs::TabId, to: window::Id) -> Task<HostMessage> {
        self.transfer_tab_with(tab, to, true)
    }

    /// `select` makes the destination show the moved tab. A merge leaves the
    /// destination's current tab selected.
    fn transfer_tab_with(
        &mut self,
        tab: tabs::TabId,
        to: window::Id,
        select: bool,
    ) -> Task<HostMessage> {
        let Some(from) = self.locate(tab) else {
            return Task::none();
        };
        if from == to || !self.windows.contains_key(&to) {
            return Task::none();
        }
        let Some(source) = self.windows.get_mut(&from) else {
            return Task::none();
        };
        let Some((slot, session, source_task)) = source.export_tab(tab) else {
            return Task::none();
        };
        let Some(dest) = self.windows.get_mut(&to) else {
            if let Some(source) = self.windows.get_mut(&from) {
                let _ = source.import_tab(slot, session, true);
            }
            self.sync_directory(from);
            return source_task.map(move |message| HostMessage::Window(from, message));
        };
        let dest_task = dest.import_tab(slot, session, select);
        self.sync_directory(from);
        self.sync_directory(to);
        self.rehome_print_if_source_empty(from, to);
        Task::batch([
            source_task.map(move |message| HostMessage::Window(from, message)),
            dest_task.map(move |message| HostMessage::Window(to, message)),
        ])
    }

    /// Print stays on a window that still has documents. Once the last tab has
    /// left, the in-flight job follows that tab so a later close of the source
    /// does not drop the result.
    fn rehome_print_if_source_empty(&mut self, from: window::Id, to: window::Id) {
        let empty = self.windows.get(&from).is_some_and(|app| {
            app.tab_slots.is_empty() || app.tab_slots.iter().all(|slot| slot.closing)
        });
        if !empty {
            return;
        }
        let Some(source) = self.windows.get_mut(&from) else {
            return;
        };
        let Some(pipe) = source.detach_print_pipe() else {
            return;
        };
        let Some(dest) = self.windows.get_mut(&to) else {
            if let Some(source) = self.windows.get_mut(&from) {
                let _ = source.adopt_print_pipe(pipe);
            }
            return;
        };
        if let Err(pipe) = dest.adopt_print_pipe(pipe)
            && let Some(source) = self.windows.get_mut(&from)
        {
            let _ = source.adopt_print_pipe(*pipe);
        }
    }

    fn begin_or_drop(
        &mut self,
        origin: window::Id,
        tab: tabs::TabId,
        at: Option<Point>,
        merge_only: bool,
    ) -> Task<HostMessage> {
        if (!merge_only && at.is_none())
            || self.windows.len() < 2
            || !self.windows.contains_key(&origin)
        {
            if merge_only {
                self.restore_move(origin, tab, false);
                return Task::none();
            }
            return self.begin_transfer(origin, tab);
        }
        let ids: Vec<_> = self.windows.keys().copied().collect();
        self.pending_hit = Some(PendingHit {
            origin,
            tab,
            target: None,
            on_source: false,
            merge_only,
            waiting: ids.len(),
        });
        Task::batch(ids.into_iter().map(|window| {
            super::native_window::cursor_over_window_task(window).map(move |over| {
                HostMessage::DetachHit {
                    origin,
                    tab,
                    window,
                    over,
                }
            })
        }))
    }

    fn collect_detach_hit(
        &mut self,
        origin: window::Id,
        tab: tabs::TabId,
        window: window::Id,
        over: bool,
    ) -> Task<HostMessage> {
        let matches = self
            .pending_hit
            .as_ref()
            .is_some_and(|hit| hit.origin == origin && hit.tab == tab);
        if !matches {
            return Task::none();
        }
        let hit = self.pending_hit.as_mut().expect("pending hit");
        if over && window == origin {
            hit.on_source = true;
        } else if over {
            hit.target = Some(window);
        }
        hit.waiting = hit.waiting.saturating_sub(1);
        if hit.waiting > 0 {
            return Task::none();
        }
        let hit = self.pending_hit.take().expect("pending hit");
        // Still over the source: the pointer left the tab bar but not the window.
        if !hit.on_source
            && let Some(target) = hit.target
        {
            return if hit.merge_only {
                self.move_single_tab_now(hit.origin, hit.tab, target)
            } else {
                self.move_tab_now(hit.origin, hit.tab, target)
            };
        }
        if hit.merge_only {
            self.restore_move(hit.origin, hit.tab, false);
            return Task::none();
        }
        self.begin_transfer(hit.origin, hit.tab)
    }

    fn move_single_tab_now(
        &mut self,
        origin: window::Id,
        tab: tabs::TabId,
        to: window::Id,
    ) -> Task<HostMessage> {
        // A last-tab gesture can outlive a closed or changed window. Do not
        // move a session that has since been transferred by another action.
        if self.locate(tab) != Some(origin) || !self.windows.contains_key(&to) || origin == to {
            self.restore_move(origin, tab, false);
            return Task::none();
        }
        if self.windows[&origin].tab_transition_blocked()
            || self.windows[&to].tab_transition_blocked()
        {
            self.restore_move(origin, tab, true);
            return Task::none();
        }
        self.move_tab_now(origin, tab, to)
    }

    fn move_tab_now(
        &mut self,
        origin: window::Id,
        tab: tabs::TabId,
        to: window::Id,
    ) -> Task<HostMessage> {
        if origin == to || !self.windows.contains_key(&to) {
            self.restore_move(origin, tab, origin != to);
            return Task::none();
        }
        let busy = self
            .windows
            .get(&origin)
            .is_some_and(|app| app.document_busy())
            || self.windows.get(&to).is_some_and(|app| app.document_busy());
        if busy {
            if let Some(app) = self.windows.get_mut(&origin) {
                app.restore_detached_tab(tab);
                app.notify(
                    app.language.pick(
                        "请等待当前操作完成后再移动标签页",
                        "Please wait for the current operation to finish before moving tabs",
                    ),
                    Tone::Info,
                );
            }
            return Task::none();
        }
        let task = self.transfer_tab(tab, to);
        if self.locate(tab) != Some(to) {
            self.restore_move(origin, tab, true);
            return task;
        }
        Task::batch([task, self.raise_window(to)])
    }

    /// The window that received a drop becomes the foreground window. A newly
    /// created window already comes forward; an existing one does not.
    fn raise_window(&self, id: window::Id) -> Task<HostMessage> {
        if cfg!(test) || !self.windows.contains_key(&id) {
            return Task::none();
        }
        window::run(id, super::native_window::raise_to_front).map(|()| HostMessage::Idle)
    }

    fn restore_move(&mut self, origin: window::Id, tab: tabs::TabId, notify: bool) {
        let Some(app) = self.windows.get_mut(&origin) else {
            return;
        };
        app.restore_detached_tab(tab);
        if notify {
            app.notify(
                app.language.pick(
                    "无法将标签页移到该窗口。",
                    "Could not move the tab into that window.",
                ),
                Tone::Error,
            );
        }
    }

    /// Moves every tab from the other windows into `dest` in one commit.
    fn menu_target(&self, fallback: window::Id) -> Option<window::Id> {
        self.windows
            .iter()
            .find_map(|(&id, app)| app.window_rt.focused.then_some(id))
            .or_else(|| self.windows.contains_key(&fallback).then_some(fallback))
            .or_else(|| self.windows.keys().next().copied())
    }

    fn merge_all_windows(&mut self, id: window::Id) -> Task<HostMessage> {
        let moved = self.merge_siblings(id);
        let legacy = self.windows.get_mut(&id).map_or_else(Task::none, |app| {
            let merge = app.merge_all_windows();
            let menu_sync = app.sync_menu_task();
            Task::batch([merge, menu_sync]).map(move |message| HostMessage::Window(id, message))
        });
        Task::batch([moved, legacy])
    }

    /// A stale generation or a busy document moves nothing. Paths are not
    /// collapsed: two live sessions of the same file both stay.
    fn merge_siblings(&mut self, dest: window::Id) -> Task<HostMessage> {
        if !self.windows.contains_key(&dest) {
            return Task::none();
        }
        self.forget_unloaded_duplicates();
        for id in self.windows.keys().copied().collect::<Vec<_>>() {
            self.sync_directory(id);
        }
        if self.windows.values().any(|app| app.document_busy()) {
            self.notify_window(
                dest,
                "请等待当前操作完成后再合并窗口",
                "Please wait for the current operation to finish before merging windows",
                Tone::Info,
            );
            return Task::none();
        }
        let Some(plan) = self.plan_merge(dest) else {
            self.notify_window(
                dest,
                "无法合并窗口。",
                "Could not merge windows.",
                Tone::Error,
            );
            return Task::none();
        };
        if plan.is_empty() {
            return Task::none();
        }
        self.commit_merge(dest, plan)
    }

    fn plan_merge(&self, dest: window::Id) -> Option<Vec<(tabs::TabId, window::Id, u64)>> {
        let mut sources: Vec<_> = self
            .windows
            .keys()
            .copied()
            .filter(|id| *id != dest)
            .collect();
        sources.sort_by_key(|id| {
            self.windows[id]
                .tab_slots
                .first()
                .map(|slot| slot.title.clone())
                .unwrap_or_default()
        });
        let mut plan = Vec::new();
        for source in sources {
            let app = self.windows.get(&source)?;
            for slot in &app.tab_slots {
                if slot.closing {
                    continue;
                }
                let elsewhere = self.windows.iter().any(|(&id, other)| {
                    id != source
                        && other
                            .tab_slots
                            .iter()
                            .any(|other_slot| other_slot.id == slot.id && !other_slot.closing)
                });
                if elsewhere {
                    return None;
                }
                let generation = app
                    .tab
                    .get(slot.id)
                    .map(|session| session.load_generation)
                    .unwrap_or(0);
                plan.push((slot.id, source, generation));
            }
        }
        Some(plan)
    }

    fn commit_merge(
        &mut self,
        dest: window::Id,
        plan: Vec<(tabs::TabId, window::Id, u64)>,
    ) -> Task<HostMessage> {
        for (tab, from, generation) in &plan {
            let current = self.sessions.locations.get(tab).is_some_and(|location| {
                location.window == *from && location.load_generation == *generation
            });
            if !current || !self.windows.contains_key(&dest) || !self.windows.contains_key(from) {
                self.notify_window(
                    dest,
                    "无法合并窗口。",
                    "Could not merge windows.",
                    Tone::Error,
                );
                return Task::none();
            }
        }
        let mut tasks = Vec::new();
        let mut moved = Vec::new();
        for (tab, from, _) in plan {
            // Exporting one tab can activate the next and bump its generation.
            // That is this merge, not an external change. Only a tab that left
            // its window aborts the rest.
            if self.locate(tab) != Some(from) {
                tasks.extend(self.rollback_merge(&moved));
                self.notify_window(
                    dest,
                    "无法合并窗口。",
                    "Could not merge windows.",
                    Tone::Error,
                );
                return Task::batch(tasks);
            }
            let task = self.transfer_tab_with(tab, dest, false);
            if self.locate(tab) != Some(dest) {
                tasks.push(task);
                tasks.extend(self.rollback_merge(&moved));
                self.notify_window(
                    dest,
                    "无法合并窗口。",
                    "Could not merge windows.",
                    Tone::Error,
                );
                return Task::batch(tasks);
            }
            tasks.push(task);
            moved.push((tab, from));
        }
        let sources: HashSet<_> = moved.iter().map(|(_, from)| *from).collect();
        for source in sources {
            let empty = self.windows.get(&source).is_some_and(|app| {
                app.tab_slots.iter().all(|slot| slot.closing) || app.tab_slots.is_empty()
            });
            if empty {
                tasks.push(self.close(source));
            }
        }
        self.refresh_siblings();
        Task::batch(tasks)
    }

    fn rollback_merge(&mut self, moved: &[(tabs::TabId, window::Id)]) -> Vec<Task<HostMessage>> {
        let mut tasks = Vec::new();
        for (tab, from) in moved.iter().rev() {
            if self.windows.contains_key(from) {
                tasks.push(self.transfer_tab_with(*tab, *from, false));
            }
        }
        tasks
    }

    fn notify_window(
        &mut self,
        window: window::Id,
        zh: &'static str,
        en: &'static str,
        tone: Tone,
    ) {
        if let Some(app) = self.windows.get_mut(&window) {
            let text = app.language.pick(zh, en);
            app.notify(text, tone);
        }
    }

    /// A zero-width leftover can still list a tab whose session already moved.
    /// Drop that slot so it does not make the whole merge look inconsistent.
    fn forget_unloaded_duplicates(&mut self) {
        let mut loaded_at = HashMap::<tabs::TabId, window::Id>::new();
        for (&id, app) in &self.windows {
            for slot in &app.tab_slots {
                if !slot.closing && app.tab.get(slot.id).is_some() {
                    loaded_at.insert(slot.id, id);
                }
            }
        }
        let windows: Vec<_> = self.windows.keys().copied().collect();
        for id in windows {
            let Some(app) = self.windows.get_mut(&id) else {
                continue;
            };
            let drop_ids: Vec<_> = app
                .tab_slots
                .iter()
                .filter(|slot| {
                    !slot.closing
                        && app.tab.get(slot.id).is_none()
                        && loaded_at.get(&slot.id).is_some_and(|owner| *owner != id)
                })
                .map(|slot| slot.id)
                .collect();
            if drop_ids.is_empty() {
                continue;
            }
            app.tab_slots.retain(|slot| !drop_ids.contains(&slot.id));
        }
    }

    fn refresh_siblings(&mut self) {
        let siblings = self.windows.len() > 1;
        for app in self.windows.values_mut() {
            app.sibling_windows = siblings;
        }
    }

    fn begin_transfer(&mut self, origin: window::Id, tab: tabs::TabId) -> Task<HostMessage> {
        self.sync_directory(origin);
        let generation = self
            .sessions
            .locations
            .get(&tab)
            .filter(|location| location.window == origin)
            .map(|location| location.load_generation);
        let Some(generation) = generation else {
            if let Some(app) = self.windows.get_mut(&origin) {
                app.restore_detached_tab(tab);
            }
            return Task::none();
        };
        self.queued.push_back(QueuedOpen::Transfer {
            origin,
            tab,
            generation,
        });
        self.open_next()
    }

    /// Moves the reserved tab into a window that has reported its first size.
    fn commit_transfer(&mut self, window_id: window::Id) -> Task<HostMessage> {
        let Some(pending) = self.pending_transfer.take() else {
            return Task::none();
        };
        if pending.window != window_id {
            self.pending_transfer = Some(pending);
            return Task::none();
        }
        let current = self
            .sessions
            .locations
            .get(&pending.tab)
            .is_some_and(|location| {
                location.window == pending.origin && location.load_generation == pending.generation
            });
        if !current || !self.windows.contains_key(&pending.window) {
            self.restore_transfer(&pending);
            return if self.windows.contains_key(&pending.window) {
                self.close(pending.window)
            } else {
                Task::none()
            };
        }
        self.transfer_tab(pending.tab, pending.window)
    }

    fn restore_transfer(&mut self, pending: &PendingTransfer) {
        if let Some(app) = self.windows.get_mut(&pending.origin) {
            app.restore_detached_tab(pending.tab);
            app.notify(
                app.language
                    .pick("无法打开独立窗口。", "Could not open a new window."),
                Tone::Error,
            );
        }
    }

    fn expire_transfers(&mut self) -> Task<HostMessage> {
        let mut tasks = Vec::new();
        if self
            .opening
            .as_ref()
            .is_some_and(|opening| opening.started.elapsed() > TRANSFER_TIMEOUT)
        {
            let opening = self.opening.take().expect("timed out opening");
            if let OpenKind::Transfer { tab, .. } = opening.kind {
                self.cancelled.insert(opening.id);
                if let Some(app) = self.windows.get_mut(&opening.origin) {
                    app.restore_detached_tab(tab);
                    app.notify(
                        app.language
                            .pick("无法打开独立窗口。", "Could not open a new window."),
                        Tone::Error,
                    );
                }
                tasks.push(self.open_next());
            } else {
                self.opening = Some(opening);
            }
        }
        if self
            .pending_transfer
            .as_ref()
            .is_some_and(|pending| pending.started.elapsed() > TRANSFER_TIMEOUT)
        {
            let pending = self.pending_transfer.take().expect("timed out transfer");
            self.restore_transfer(&pending);
            tasks.push(self.close(pending.window));
        }
        Task::batch(tasks)
    }

    fn locate(&self, tab: tabs::TabId) -> Option<window::Id> {
        self.windows.iter().find_map(|(&id, app)| {
            app.tab_slots
                .iter()
                .any(|slot| slot.id == tab)
                .then_some(id)
        })
    }

    fn sync_directory(&mut self, id: window::Id) {
        let Some(app) = self.windows.get(&id) else {
            self.sessions
                .locations
                .retain(|_, location| location.window != id);
            return;
        };
        let live: Vec<_> = app
            .tab_slots
            .iter()
            .map(|slot| {
                (
                    slot.id,
                    app.tab
                        .get(slot.id)
                        .map(|session| session.load_generation)
                        .unwrap_or(0),
                )
            })
            .collect();
        self.sessions
            .locations
            .retain(|tab, location| location.window != id || live.iter().any(|(id, _)| id == tab));
        for (tab, load_generation) in live {
            self.sessions.locations.insert(
                tab,
                SessionLocation {
                    window: id,
                    load_generation,
                },
            );
        }
    }

    fn finish_opening(
        &mut self,
        id: window::Id,
        result: Result<window::Id, window::OpenError>,
    ) -> Task<HostMessage> {
        if self.opening.as_ref().is_none_or(|pending| pending.id != id) {
            return Task::none();
        }
        let pending = self.opening.take().expect("matched opening request");
        let task = match result {
            Ok(opened) if self.windows.contains_key(&pending.origin) => {
                let (app, boot) = App::boot_window(
                    pending.options,
                    opened,
                    false,
                    self.engine_waker.clone(),
                    Task::none(),
                );
                self.windows.insert(opened, app);
                self.sync_directory(opened);
                self.refresh_siblings();
                if let OpenKind::Transfer { tab, generation } = pending.kind {
                    self.pending_transfer = Some(PendingTransfer {
                        window: opened,
                        origin: pending.origin,
                        tab,
                        generation,
                        started: pending.started,
                    });
                }
                Task::batch([
                    Self::ready(opened),
                    boot.map(move |message| HostMessage::Window(opened, message)),
                ])
            }
            Ok(opened) => window::close(opened),
            Err(error) => {
                if let OpenKind::Transfer { tab, .. } = pending.kind
                    && let Some(app) = self.windows.get_mut(&pending.origin)
                {
                    app.restore_detached_tab(tab);
                }
                if let Some(app) = self.windows.get_mut(&pending.origin) {
                    app.notify(
                        format!(
                            "{} {error:?}",
                            app.language
                                .pick("无法打开独立窗口。", "Could not open a new window.")
                        ),
                        Tone::Error,
                    );
                }
                Task::none()
            }
        };
        Task::batch([task, self.open_next()])
    }

    fn close(&mut self, id: window::Id) -> Task<HostMessage> {
        let mut tasks = Vec::new();
        if let Some(pending) = self.pending_transfer.as_ref()
            && (pending.window == id || pending.origin == id)
        {
            let pending = self.pending_transfer.take().expect("pending transfer");
            if pending.window == id {
                if let Some(app) = self.windows.get_mut(&pending.origin) {
                    app.restore_detached_tab(pending.tab);
                }
            } else {
                tasks.push(self.close(pending.window));
            }
        }
        if let Some(opening) = self.opening.as_ref()
            && opening.origin == id
            && matches!(opening.kind, OpenKind::Transfer { .. })
        {
            self.cancelled.insert(opening.id);
            self.opening = None;
        }
        let Some(app) = self.windows.remove(&id) else {
            return Task::batch(tasks);
        };
        if app.window_rt.process_entry {
            crate::instance::unregister_current_window();
        }
        self.sessions
            .locations
            .retain(|_, location| location.window != id);
        if self
            .pending_hit
            .as_ref()
            .is_some_and(|hit| hit.origin == id)
        {
            self.pending_hit = None;
        }
        self.refresh_siblings();
        let closing_last = self.windows.is_empty();
        if closing_last {
            app.persist_quit_tabs();
        }
        let saved_prefs = app.window_rt.saved;
        let save_pos = !cfg!(test) && !app.window_maximized;
        tasks.push(if save_pos {
            window::is_minimized(id).then(move |minimized| {
                if minimized == Some(true) {
                    let _ = crate::preferences::save_window_preferences(saved_prefs);
                    return close_native_window(id, closing_last);
                }
                window::position(id).then(move |pos| {
                    if let Some(point) = pos {
                        let mut prefs = saved_prefs;
                        if !crate::preferences::position_is_iconic(point.x, point.y) {
                            prefs.x = Some(point.x);
                            prefs.y = Some(point.y);
                        }
                        let _ = crate::preferences::save_window_preferences(prefs);
                    }
                    close_native_window(id, closing_last)
                })
            })
        } else if closing_last {
            // Exit with the last native window still registered. Closing it
            // first can leave the daemon with no window to wake the loop.
            iced::exit()
        } else {
            window::close(id)
        });
        Task::batch(tasks)
    }

    fn subscription(&self) -> Subscription<HostMessage> {
        Subscription::batch(self.windows.iter().map(|(&id, app)| {
            app.subscription()
                .with(id)
                .map(|(id, message)| HostMessage::Window(id, message))
        }))
    }

    fn view(&self, id: window::Id) -> Element<'_, HostMessage> {
        if let Some(app) = self.windows.get(&id) {
            app.view()
                .map(move |message| HostMessage::Window(id, message))
        } else {
            iced::widget::space().into()
        }
    }
}

fn close_native_window(id: window::Id, closing_last: bool) -> Task<HostMessage> {
    if closing_last {
        // Exit with the last native window still registered. Closing it
        // first can leave the daemon with no window to wake the loop.
        iced::exit()
    } else {
        window::close(id)
    }
}

fn screen_cursor_logical_position() -> Option<Point> {
    #[cfg(all(windows, not(test)))]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        unsafe {
            GetCursorPos(&mut pt).ok()?;
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let scale = dpi_x.max(96) as f32 / 96.0;
            Some(Point::new(pt.x as f32 / scale, pt.y as f32 / scale))
        }
    }
    #[cfg(not(all(windows, not(test))))]
    {
        None
    }
}

pub(super) fn run(options: Options) -> iced::Result {
    crate::trace::mark("host starting");
    let saved = crate::preferences::load_window_preferences();
    let position = match (saved.x, saved.y) {
        (Some(x), Some(y))
            if options.window_size.is_none()
                && native_window::saved_origin_on_screen(x, y, saved.width, saved.height) =>
        {
            window::Position::Specific(Point::new(x, y))
        }
        _ => window::Position::Default,
    };
    #[cfg(windows)]
    {
        let hidden = crate::preferences::load_hidden_preferences();
        let theme_mode = if options.light {
            crate::preferences::ThemeMode::Light
        } else {
            crate::preferences::load_theme()
        };
        let chrome = options
            .chrome
            .or(hidden.chrome)
            .unwrap_or_else(crate::ui::theme::ChromeStyle::platform_default);
        let palette = resolve_palette(
            theme_mode,
            crate::preferences::system_is_light(),
            chrome,
            hidden.accent,
        );
        native_window::arm_startup_frame(
            native_window::window_border_color(palette),
            native_window::window_canvas_color(palette),
            palette.is_dark,
        );
        iced_winit::on_native_window_created(
            native_window::acknowledge_native_window,
            native_window::reveal_native_window,
            native_window::finish_startup_frame,
        );
    }

    let settings = window::Settings {
        size: options
            .window_size
            .unwrap_or_else(|| Size::new(saved.width, saved.height)),
        position,
        min_size: Some(Size::new(560.0, 380.0)),
        visible: !cfg!(windows),
        decorations: cfg!(target_os = "macos"),
        // DirectComposition needs a transparent HWND. The UI still paints an
        // opaque canvas, so the window does not look see-through.
        transparent: crate::preferences::windows_direct_composition(),
        exit_on_close_request: false,
        icon: window_icon(),
        #[cfg(windows)]
        platform_specific: window::settings::PlatformSpecific {
            undecorated_shadow: true,
            corner_preference: window::settings::platform::CornerPreference::Round,
            ..window::settings::PlatformSpecific::default()
        },
        #[cfg(target_os = "macos")]
        platform_specific: window::settings::PlatformSpecific {
            title_hidden: true,
            titlebar_transparent: true,
            fullsize_content_view: true,
        },
        ..window::Settings::default()
    };

    #[cfg(windows)]
    crate::trace::detail("requested", || {
        format!(
            "logical={}x{} file={} shadow={} round=true",
            settings.size.width,
            settings.size.height,
            options.file.is_some(),
            settings.platform_specific.undecorated_shadow
        )
    });

    iced::daemon(
        move || WindowHost::boot(options.clone(), settings.clone()),
        WindowHost::update,
        WindowHost::view,
    )
    .executor::<Executor>()
    .title(|host: &WindowHost, id| {
        host.windows
            .get(&id)
            .map_or_else(|| "Folio Flow".into(), App::title)
    })
    .theme(|host: &WindowHost, id| host.windows.get(&id).map(App::theme))
    .subscription(WindowHost::subscription)
    .settings(iced::Settings {
        id: Some("Folio Flow".into()),
        default_text_size: ui::theme::TEXT_UI.into(),
        default_font: ui::font(),
        ..iced::Settings::default()
    })
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_secondary_open_keeps_original_app_and_allows_retry() {
        let origin = window::Id::unique();
        let (engine_waker, _woken) = mpsc::unbounded();
        let (mut app, _) = App::boot_window(
            Options::default(),
            origin,
            true,
            engine_waker.clone(),
            Task::none(),
        );
        app.tab.page_input = "17".into();
        let mut host = WindowHost {
            windows: HashMap::from([(origin, app)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
            cancelled: HashSet::new(),
            pending_transfer: None,
            pending_hit: None,
            pending_page_drop: None,
            sessions: SessionDirectory::default(),
            engine_waker,
        };
        let _ = host.update(HostMessage::Window(
            origin,
            Message::OpenHostedWindow(PathBuf::from("other.pdf")),
        ));
        let pending = host.opening.as_ref().unwrap().id;
        let _ = host.update(HostMessage::Opened(
            window::Id::unique(),
            Err(window::OpenError::Native("too late".into())),
        ));
        assert_eq!(host.opening.as_ref().unwrap().id, pending);

        let _ = host.update(HostMessage::Opened(
            pending,
            Err(window::OpenError::Surface("injected".into())),
        ));
        assert_eq!(host.windows.len(), 1);
        assert_eq!(host.windows[&origin].tab.page_input, "17");
        assert!(host.windows[&origin].toast.is_some());
        assert!(host.opening.is_none());

        let _ = host.update(HostMessage::Window(
            origin,
            Message::OpenHostedWindow(PathBuf::from("retry.pdf")),
        ));
        assert_ne!(host.opening.as_ref().unwrap().id, pending);
    }

    #[test]
    fn transferred_session_keeps_engine_results_after_origin_closes() {
        let origin = window::Id::unique();
        let dest = window::Id::unique();
        let (engine_waker, _woken) = mpsc::unbounded();
        let (mut source, _) = App::boot_window(
            Options::default(),
            origin,
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let (target, _) = App::boot_window(
            Options::default(),
            dest,
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let tab = source.bind_welcome_tab_for_test("kept.pdf");
        source.tab.reading_suppressed = true;
        source.tab.load_generation = 4;
        let engine = source.tab.active_flag.clone();
        let _ = source
            .tab
            .event_sink
            .send(engine::Event::Copied("queued".into()));
        source.tab.pending.store(true, Ordering::SeqCst);
        let mut host = WindowHost {
            windows: HashMap::from([(origin, source), (dest, target)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
            cancelled: HashSet::new(),
            pending_transfer: None,
            pending_hit: None,
            pending_page_drop: None,
            sessions: SessionDirectory::default(),
            engine_waker,
        };
        host.sync_directory(origin);
        host.sync_directory(dest);

        let _ = host.transfer_tab(tab, window::Id::unique());
        assert!(host.windows[&origin].tab.reading_suppressed);
        assert!(Arc::ptr_eq(&engine, &host.windows[&origin].tab.active_flag));

        let _ = host.transfer_tab(tab, dest);
        assert!(
            !host.windows[&origin]
                .tab_slots
                .iter()
                .any(|slot| slot.id == tab)
        );
        assert!(host.windows[&dest].tab.reading_suppressed);
        assert!(!host.windows[&origin].tab.reading_suppressed);
        assert_eq!(host.windows[&dest].tab.load_generation, 4);
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert!(!Arc::ptr_eq(
            &engine,
            &host.windows[&origin].tab.active_flag
        ));
        assert_eq!(host.sessions.locations[&tab].window, dest);
        assert_eq!(host.sessions.locations[&tab].load_generation, 4);
        assert!(host.windows[&origin].toast.is_none());
        assert!(
            host.windows[&dest]
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.contains("剪贴板"))
        );

        host.windows.get_mut(&dest).unwrap().toast = None;
        let sink = host.windows[&dest].tab.event_sink.clone();
        let pending = host.windows[&dest].tab.pending.clone();
        let _ = host.close(origin);
        assert!(!host.windows.contains_key(&origin));
        assert_eq!(host.sessions.locations[&tab].window, dest);
        let _ = sink.send(engine::Event::Copied("after close".into()));
        pending.store(true, Ordering::SeqCst);
        let _ = host.deliver_engine_wake();
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert!(host.windows[&dest].tab.reading_suppressed);
        assert!(
            host.windows[&dest]
                .toast
                .as_ref()
                .is_some_and(|toast| toast.text.contains("剪贴板"))
        );
    }

    #[test]
    fn detach_waits_for_the_new_window_and_keeps_the_source_tab_on_failure() {
        let origin = window::Id::unique();
        let (engine_waker, _woken) = mpsc::unbounded();
        let (mut source, _) = App::boot_window(
            Options::default(),
            origin,
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let (mut other, _) = App::boot_window(
            Options::default(),
            window::Id::unique(),
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let kept = source.bind_welcome_tab_for_test("kept.pdf");
        let moving = other.bind_welcome_tab_for_test("moved.pdf");
        other.tab.reading_suppressed = true;
        other.tab.load_generation = 9;
        let moved_engine = other.tab.active_flag.clone();
        let (slot, session, _) = other.export_loaded_tab(moving).expect("loaded tab");
        let _ = source.import_loaded_tab(slot, session, true);
        let mut host = WindowHost {
            windows: HashMap::from([(origin, source)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
            cancelled: HashSet::new(),
            pending_transfer: None,
            pending_hit: None,
            pending_page_drop: None,
            sessions: SessionDirectory::default(),
            engine_waker,
        };
        host.sync_directory(origin);
        host.windows
            .get_mut(&origin)
            .unwrap()
            .tab_slots
            .iter_mut()
            .find(|slot| slot.id == moving)
            .unwrap()
            .width = Tween::new(0.0);
        let still_there = |host: &WindowHost| {
            host.windows[&origin]
                .tab_slots
                .iter()
                .any(|slot| slot.id == moving)
        };

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: None,
            },
        ));
        let opening = host.opening.as_ref().unwrap().id;
        let _ = host.update(HostMessage::Opened(
            opening,
            Err(window::OpenError::Surface("injected".into())),
        ));
        assert!(still_there(&host));
        assert_eq!(
            host.windows[&origin]
                .tab_slots
                .iter()
                .find(|slot| slot.id == moving)
                .unwrap()
                .width
                .to,
            1.0
        );
        assert!(host.windows[&origin].toast.is_some());
        host.windows.get_mut(&origin).unwrap().toast = None;

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: None,
            },
        ));
        let opening = host.opening.as_ref().unwrap().id;
        let _ = host.update(HostMessage::Opened(opening, Ok(opening)));
        assert!(still_there(&host));
        assert!(host.pending_transfer.is_some());
        let _ = host.update(HostMessage::Window(opening, Message::CloseHostedWindow));
        assert!(still_there(&host));
        assert!(host.pending_transfer.is_none());
        assert!(!host.windows.contains_key(&opening));

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: None,
            },
        ));
        let opening = host.opening.as_ref().unwrap().id;
        host.opening.as_mut().unwrap().started =
            Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
        let _ = host.update(HostMessage::Window(origin, Message::Tick(Instant::now())));
        assert!(host.opening.is_none());
        assert!(host.cancelled.contains(&opening));
        let _ = host.update(HostMessage::Opened(opening, Ok(opening)));
        assert_eq!(host.windows.len(), 1);
        assert!(still_there(&host));
        host.windows.get_mut(&origin).unwrap().toast = None;

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: None,
            },
        ));
        let opening = host.opening.as_ref().unwrap().id;
        let _ = host.update(HostMessage::Opened(opening, Ok(opening)));
        let _ = host.update(HostMessage::Window(
            opening,
            Message::WindowSize(Size::new(900.0, 700.0)),
        ));
        assert!(host.pending_transfer.is_none());
        assert!(!still_there(&host));
        assert_eq!(host.windows[&origin].active_tab_id, Some(kept));
        assert!(host.windows[&opening].tab.reading_suppressed);
        assert_eq!(host.windows[&opening].tab.load_generation, 9);
        assert!(Arc::ptr_eq(
            &moved_engine,
            &host.windows[&opening].tab.active_flag
        ));
        assert_eq!(host.sessions.locations[&moving].window, opening);
        assert_eq!(host.sessions.locations[&kept].window, origin);
    }

    #[test]
    fn moved_pdf_keeps_identity_and_does_not_reload() {
        let (mut host, origin, dest) = two_windows();
        let path = crate::engine::tests::fixture_path();
        let loads_before = crate::engine::document_load_count();
        let _ = host.update(HostMessage::Window(
            origin,
            Message::WindowSize(Size::new(1280.0, 800.0)),
        ));
        host.windows.get_mut(&origin).unwrap().open(path);
        let deadline = Instant::now() + Duration::from_secs(20);
        while host.windows[&origin].document().is_none() {
            assert!(Instant::now() < deadline, "the pdf never opened");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
        }
        assert!(crate::engine::document_load_count() > loads_before);
        let mut edited = host.windows[&origin].tab.edits.current().clone();
        edited.rotate_slots(&[0], 1);
        assert!(
            host.windows
                .get_mut(&origin)
                .unwrap()
                .tab
                .edits
                .commit(edited)
        );
        let source_page = host.windows[&origin].tab.viewer_order.source_at(0);
        let page_rect = host.windows[&origin].tab.viewer.page_rect(0);
        let page_size = host.windows[&origin].tab.viewer.size(0);
        let page_view = crate::annotation::geometry::PageView::new(
            page_rect,
            Size::new(page_size.width, page_size.height),
            0,
            crate::engine::NormalizedCrop::FULL,
        );
        assert!(
            host.windows
                .get_mut(&origin)
                .unwrap()
                .tab
                .annotation
                .insert_pasted_text_annotation(
                    source_page,
                    page_view,
                    page_rect.center(),
                    "Keep me".into(),
                )
        );
        host.windows
            .get_mut(&origin)
            .unwrap()
            .tab
            .viewer
            .zoom_to(1.5, None);
        let zoom = host.windows[&origin].tab.viewer.zoom();
        let reading = host.windows[&origin].tab.viewer.reading_position();
        host.windows.get_mut(&origin).unwrap().tab.find.query = "paragraph".into();
        host.windows.get_mut(&origin).unwrap().search();
        assert!(host.windows[&origin].tab.find.searching);
        host.sync_directory(origin);
        let tab = host.windows[&origin].active_tab_id.expect("opened tab");
        let generation = host.windows[&origin].tab.load_generation;
        let engine = host.windows[&origin].tab.active_flag.clone();
        let doc = host.windows[&origin].document().expect("pdf").clone();
        let loads = crate::engine::document_load_count();
        assert_eq!(host.windows[&origin].live_tab_count(), 1);

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DropSingleTab {
                tab,
                to: Some(dest),
            },
        ));

        let arrived = &host.windows[&dest];
        assert_eq!(arrived.active_tab_id, Some(tab));
        assert_eq!(arrived.tab.load_generation, generation);
        assert!(Arc::ptr_eq(&engine, &arrived.tab.active_flag));
        assert!(Arc::ptr_eq(&doc, arrived.document().expect("same pdf")));
        assert!(arrived.is_dirty());
        assert!(arrived.tab.annotation.is_dirty());
        assert!(arrived.tab.annotation.has_any_annotations());
        assert_eq!(arrived.tab.edits.current().rotation_of(0), 1);
        assert!((arrived.tab.viewer.zoom() - zoom).abs() < 0.001);
        assert_eq!(arrived.tab.viewer.reading_position().page, reading.page);
        assert!((arrived.tab.viewer.reading_position().top - reading.top).abs() < 0.1);
        let deadline = Instant::now() + Duration::from_secs(20);
        while host.windows[&dest].tab.find.searching {
            assert!(Instant::now() < deadline, "the search never finished");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
        }
        assert_eq!(host.windows[&dest].tab.viewer.match_count(), 2);
        assert!(host.windows.get_mut(&dest).unwrap().tab.edits.undo());
        assert_eq!(host.windows[&dest].tab.edits.current().rotation_of(0), 0);
        assert!(host.windows[&dest].tab.annotation.has_any_annotations());
        assert_eq!(crate::engine::document_load_count(), loads);
        assert!(host.windows[&origin].document().is_none());
    }

    #[test]
    fn moved_pdf_keeps_decoded_images() {
        let (mut host, origin, dest) = two_windows();
        let size = Size::new(1280.0, 800.0);
        for window in [origin, dest] {
            let _ = host.update(HostMessage::Window(window, Message::WindowSize(size)));
        }
        host.windows
            .get_mut(&origin)
            .unwrap()
            .open(crate::engine::tests::fixture_path());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut quiet = false;
        let mut previous = None;
        loop {
            assert!(Instant::now() < deadline, "decoded pages never settled");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
            let cache = host.windows[&origin].tab.viewer.resident_cache();
            let pending = host.windows[&origin].has_pending_engine_events();
            let settled = cache.tile_bytes > 0 && !cache.thumbnails.is_empty() && !pending;
            if settled && quiet && previous.as_ref() == Some(&cache) {
                break;
            }
            quiet = settled;
            previous = Some(cache);
        }
        host.sync_directory(origin);
        let cache: crate::ui::viewer::ResidentCache =
            host.windows[&origin].tab.viewer.resident_cache();
        let tab = host.windows[&origin].active_tab_id.expect("opened tab");
        let engine = host.windows[&origin].tab.active_flag.clone();
        let loads = crate::engine::document_load_count();

        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab { tab, to: dest },
        ));

        let arrived = &host.windows[&dest];
        assert_eq!(arrived.tab.viewer.resident_cache(), cache);
        assert!(Arc::ptr_eq(&engine, &arrived.tab.active_flag));
        assert_eq!(crate::engine::document_load_count(), loads);
        assert!(host.windows[&origin].document().is_none());
    }

    #[test]
    fn save_and_export_in_flight_stay_put_then_merge_without_reload() {
        let (mut host, origin, dest) = two_windows();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("folio-transfer-save-{stamp}.pdf"));
        let markdown = std::env::temp_dir().join(format!("folio-transfer-save-{stamp}.md"));
        std::fs::copy(crate::engine::tests::fixture_path(), &path).unwrap();
        host.windows.get_mut(&origin).unwrap().open(path.clone());
        let deadline = Instant::now() + Duration::from_secs(20);
        while host.windows[&origin].document().is_none() {
            assert!(Instant::now() < deadline, "the pdf never opened");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
        }
        let mut edited = host.windows[&origin].tab.edits.current().clone();
        edited.rotate_slots(&[0], 1);
        assert!(
            host.windows
                .get_mut(&origin)
                .unwrap()
                .tab
                .edits
                .commit(edited)
        );
        host.sync_directory(origin);
        let tab = host.windows[&origin].active_tab_id.expect("opened tab");
        let engine = host.windows[&origin].tab.active_flag.clone();
        let loads = crate::engine::document_load_count();

        let _ = host.update(HostMessage::Window(origin, Message::Save));
        assert_eq!(
            host.windows[&origin]
                .tab
                .pending_job
                .as_ref()
                .map(|job| job.kind),
            Some(crate::engine::JobKind::Save)
        );
        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab { tab, to: dest },
        ));
        let _ = host.update(HostMessage::Window(dest, Message::MergeAllWindows));
        assert_eq!(host.locate(tab), Some(origin));
        assert!(host.windows[&origin].document_busy());
        assert!(host.windows[&dest].document().is_none());

        let deadline = Instant::now() + Duration::from_secs(20);
        while host.windows[&origin].document_busy() {
            assert!(Instant::now() < deadline, "the save never finished");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
        }
        assert!(!host.windows[&origin].is_dirty());
        assert_eq!(host.locate(tab), Some(origin));
        assert_eq!(crate::engine::document_load_count(), loads);

        let doc = host.windows[&origin].document().expect("saved pdf").id;
        let serial = host.windows[&origin].jobs_dialog_serial_for_test();
        host.windows.get_mut(&origin).unwrap().dialog_destination(
            doc,
            serial,
            crate::ui::dialog::Operation::Markdown,
            None,
            Some(markdown.clone()),
        );
        assert_eq!(
            host.windows[&origin]
                .tab
                .pending_job
                .as_ref()
                .map(|job| job.kind),
            Some(crate::engine::JobKind::Export)
        );
        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab { tab, to: dest },
        ));
        assert_eq!(host.locate(tab), Some(origin));
        let deadline = Instant::now() + Duration::from_secs(20);
        while host.windows[&origin].document_busy() {
            assert!(Instant::now() < deadline, "the export never finished");
            std::thread::sleep(Duration::from_millis(2));
            let _ = host.update(HostMessage::SessionsReady);
        }
        assert!(
            std::fs::read(&markdown).is_ok_and(|bytes| !bytes.is_empty()),
            "markdown export did not land"
        );
        assert_eq!(crate::engine::document_load_count(), loads);

        let generation = host.windows[&origin].tab.load_generation;
        let _ = host.update(HostMessage::Window(dest, Message::MergeAllWindows));
        assert_eq!(host.locate(tab), Some(dest));
        assert_eq!(host.windows[&dest].tab.load_generation, generation);
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert_eq!(crate::engine::document_load_count(), loads);
        assert!(!host.windows.contains_key(&origin));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&markdown);
    }

    #[test]
    fn print_follows_the_window_that_receives_the_last_tab() {
        let (mut host, origin, dest) = two_windows();
        let tab = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("printing.pdf");
        host.sync_directory(origin);
        host.windows
            .get_mut(&origin)
            .unwrap()
            .stage_print_for_test(77);
        let sender = host.windows[&origin].print_sender_for_test();

        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab { tab, to: dest },
        ));

        assert_eq!(host.locate(tab), Some(dest));
        assert_eq!(host.windows[&origin].print_request(), None);
        assert_eq!(host.windows[&dest].print_request(), Some(77));
        sender
            .send(crate::engine::PrintEvent::Finished {
                request: 77,
                cancelled: false,
            })
            .unwrap();
        host.windows[&dest].mark_print_pending_for_test();
        let _ = host.update(HostMessage::SessionsReady);
        assert_eq!(host.windows[&dest].print_request(), None);
        assert_eq!(
            host.windows[&dest]
                .toast
                .as_ref()
                .map(|toast| toast.text.as_str()),
            Some("已发送至打印机")
        );
        assert!(host.windows[&origin].toast.is_none());
    }

    fn two_windows() -> (WindowHost, window::Id, window::Id) {
        let origin = window::Id::unique();
        let dest = window::Id::unique();
        let (engine_waker, _woken) = mpsc::unbounded();
        let (source, _) = App::boot_window(
            Options::default(),
            origin,
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let (target, _) = App::boot_window(
            Options::default(),
            dest,
            false,
            engine_waker.clone(),
            Task::none(),
        );
        let mut host = WindowHost {
            windows: HashMap::from([(origin, source), (dest, target)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
            cancelled: HashSet::new(),
            pending_transfer: None,
            pending_hit: None,
            pending_page_drop: None,
            sessions: SessionDirectory::default(),
            engine_waker,
        };
        host.sync_directory(origin);
        host.sync_directory(dest);
        host.refresh_siblings();
        (host, origin, dest)
    }

    #[test]
    fn advanced_reader_options_are_shared_across_existing_windows() {
        let (mut host, a, b) = two_windows();
        for id in [a, b] {
            assert!(!host.windows[&id].hidden.high_zoom);
            assert!(host.windows[&id].hidden.scroll_inertia);
            assert_eq!(
                host.windows[&id].tab.viewer.max_zoom(),
                crate::ui::viewer::MAX_ZOOM
            );
        }
        let _ = host.update(HostMessage::Window(a, Message::ToggleHighZoom));
        let _ = host.update(HostMessage::Window(b, Message::ToggleScrollInertia));
        for id in [a, b] {
            assert!(host.windows[&id].hidden.high_zoom);
            assert!(!host.windows[&id].hidden.scroll_inertia);
            assert_eq!(
                host.windows[&id].tab.viewer.max_zoom(),
                crate::ui::viewer::EXTENDED_MAX_ZOOM
            );
        }
        let _ = host.update(HostMessage::Window(b, Message::ToggleHighZoom));
        for id in [a, b] {
            assert!(!host.windows[&id].hidden.high_zoom);
            assert_eq!(
                host.windows[&id].tab.viewer.max_zoom(),
                crate::ui::viewer::MAX_ZOOM
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn wheel_in_b_starts_before_a_settles() {
        let (mut host, a, b) = two_windows();
        for id in [a, b] {
            let viewer = &mut host.windows.get_mut(&id).unwrap().tab.viewer;
            viewer.set_viewport(Size::new(500.0, 400.0));
            viewer.set_document(Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::from("scroll-fixture.pdf"),
                title: "Scroll fixture".into(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0
                    };
                    24
                ],
                outline: Vec::new(),
            }));
        }

        let wheel = Message::Viewer(Interaction::Scrolled {
            dx: 0.0,
            dy: 2100.0,
        });
        assert!(host.local_scroll_redraw(a, &wheel));
        assert!(!host.local_scroll_redraw(a, &Message::Save));
        let _ = host.update(HostMessage::Window(a, wheel.clone()));
        let first_frame = Instant::now() + Duration::from_millis(16);
        let _ = host.update(HostMessage::Window(a, Message::Animate(first_frame)));
        assert!(host.windows[&a].tab.viewer.scrolling());
        assert!(!host.windows[&b].tab.viewer.scrolling());

        let _ = host.update(HostMessage::Window(b, wheel));
        let before = host.windows[&b].tab.viewer.page_geometry(0).unwrap().0.y;
        let _ = host.update(HostMessage::Window(b, Message::Animate(first_frame)));
        let after = host.windows[&b].tab.viewer.page_geometry(0).unwrap().0.y;
        assert!(after < before, "B must move on its first frame");
        assert!(host.windows[&a].tab.viewer.scrolling(), "don't cancel A");
    }

    fn report_hits(
        host: &mut WindowHost,
        origin: window::Id,
        dest: window::Id,
        tab: tabs::TabId,
        source_over: bool,
        dest_over: bool,
    ) {
        for (window, over) in [(origin, source_over), (dest, dest_over)] {
            let _ = host.update(HostMessage::DetachHit {
                origin,
                tab,
                window,
                over,
            });
        }
    }

    fn insert_marked_tab(
        app: &mut App,
        title: &str,
        generation: u64,
    ) -> (tabs::TabId, Arc<AtomicBool>) {
        let (waker, _woken) = mpsc::unbounded();
        let (mut donor, _) = App::boot_window(
            Options::default(),
            window::Id::unique(),
            false,
            waker,
            Task::none(),
        );
        let id = donor.bind_welcome_tab_for_test(title);
        donor.tab.reading_suppressed = true;
        donor.tab.load_generation = generation;
        let engine = donor.tab.active_flag.clone();
        let (slot, session, _) = donor.export_loaded_tab(id).expect("donor tab");
        let _ = app.import_loaded_tab(slot, session, true);
        (id, engine)
    }

    #[test]
    fn drop_onto_an_open_window_keeps_the_session() {
        let (mut host, origin, dest) = two_windows();
        let kept = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        let (moving, engine) =
            insert_marked_tab(host.windows.get_mut(&origin).unwrap(), "moved.pdf", 6);
        let kept_on_dest = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("already.pdf");
        host.sync_directory(origin);
        host.sync_directory(dest);

        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab {
                tab: moving,
                to: window::Id::unique(),
            },
        ));
        assert!(
            host.windows[&origin]
                .tab_slots
                .iter()
                .any(|slot| slot.id == moving)
        );
        assert!(host.windows[&origin].toast.is_some());
        host.windows.get_mut(&origin).unwrap().toast = None;

        host.windows
            .get_mut(&origin)
            .unwrap()
            .tab_slots
            .iter_mut()
            .find(|slot| slot.id == moving)
            .unwrap()
            .width = Tween::new(0.0);
        let _ = host.update(HostMessage::Window(
            origin,
            Message::MoveTab {
                tab: moving,
                to: dest,
            },
        ));
        assert!(host.pending_transfer.is_none());
        assert!(host.opening.is_none());
        assert_eq!(host.windows[&origin].active_tab_id, Some(kept));
        assert_eq!(host.windows[&dest].active_tab_id, Some(moving));
        assert!(host.windows[&dest].tab.reading_suppressed);
        assert_eq!(host.windows[&dest].tab.load_generation, 6);
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert_eq!(host.sessions.locations[&moving].window, dest);
        assert_eq!(host.sessions.locations[&kept].window, origin);
        assert_eq!(host.sessions.locations[&kept_on_dest].window, dest);
        assert!(host.windows[&origin].sibling_windows);
        let arrived = host.windows[&dest]
            .tab_slots
            .iter()
            .find(|slot| slot.id == moving)
            .expect("moved tab");
        assert_eq!(arrived.width.value, 1.0);
        assert!(
            host.windows[&dest]
                .tab_entries()
                .iter()
                .any(|entry| entry.width_weight > 0.01)
        );
    }

    #[test]
    fn detach_uses_a_new_window_unless_the_point_hits_another() {
        let (mut host, origin, dest) = two_windows();
        let moving = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("moved.pdf");
        host.windows
            .get_mut(&origin)
            .unwrap()
            .tab
            .reading_suppressed = true;
        host.windows.get_mut(&origin).unwrap().tab.load_generation = 3;
        let engine = host.windows[&origin].tab.active_flag.clone();
        host.sync_directory(origin);

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: Some(Point::new(100.0, 200.0)),
            },
        ));
        assert!(host.pending_hit.is_some());
        assert!(host.opening.is_none());
        report_hits(&mut host, origin, dest, moving, true, false);
        assert!(host.opening.is_some());
        assert!(
            host.windows[&origin]
                .tab_slots
                .iter()
                .any(|slot| slot.id == moving)
        );
        let opening = host.opening.take().unwrap();
        host.cancelled.insert(opening.id);

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DetachTab {
                tab: moving,
                at: Some(Point::new(1100.0, 40.0)),
            },
        ));
        report_hits(&mut host, origin, dest, moving, false, true);
        assert!(host.opening.is_none());
        assert!(host.pending_transfer.is_none());
        assert!(
            !host.windows[&origin]
                .tab_slots
                .iter()
                .any(|slot| slot.id == moving)
        );
        assert!(host.windows[&dest].tab.reading_suppressed);
        assert_eq!(host.windows[&dest].tab.load_generation, 3);
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert_eq!(host.sessions.locations[&moving].window, dest);
    }

    #[test]
    fn last_tab_hit_test_only_merges_and_never_opens_a_new_window() {
        let (mut host, origin, dest) = two_windows();
        let moving = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("moved.pdf");
        let kept = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        let app = host.windows.get_mut(&origin).unwrap();
        app.tab.reading_suppressed = true;
        app.tab.load_generation = 9;
        let engine = app.tab.active_flag.clone();
        host.sync_directory(origin);
        host.sync_directory(dest);

        for (source_over, dest_over) in [(true, false), (false, false)] {
            let _ = host.update(HostMessage::Window(
                origin,
                Message::DropSingleTab {
                    tab: moving,
                    to: None,
                },
            ));
            assert!(host.pending_hit.is_some());
            report_hits(&mut host, origin, dest, moving, source_over, dest_over);
            assert!(host.pending_hit.is_none());
            assert!(host.opening.is_none());
            assert!(host.queued.is_empty());
            assert_eq!(host.locate(moving), Some(origin));
        }

        let _ = host.update(HostMessage::Window(
            origin,
            Message::DropSingleTab {
                tab: moving,
                to: None,
            },
        ));
        report_hits(&mut host, origin, dest, moving, false, true);
        assert_eq!(host.locate(moving), Some(dest));
        assert_eq!(host.locate(kept), Some(dest));
        assert_eq!(host.windows[&dest].tab.load_generation, 9);
        assert!(host.windows[&dest].tab.reading_suppressed);
        assert!(Arc::ptr_eq(&engine, &host.windows[&dest].tab.active_flag));
        assert!(host.windows[&origin].tab_slots.is_empty());
        assert!(host.opening.is_none());
        assert!(host.queued.is_empty());
        // A stale release from the emptied origin cannot move the tab again.
        let _ = host.update(HostMessage::Window(
            origin,
            Message::DropSingleTab {
                tab: moving,
                to: Some(dest),
            },
        ));
        assert_eq!(host.locate(moving), Some(dest));
    }

    #[test]
    fn last_tab_press_move_release_and_cancel_use_only_the_merge_path() {
        use iced::futures::StreamExt;
        use iced_winit::runtime::{Action, task::into_stream};
        let (mut host, origin, dest) = two_windows();
        let moving = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("moved.pdf");
        let _ = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        host.sync_directory(origin);
        host.sync_directory(dest);
        let app = host.windows.get_mut(&origin).unwrap();
        app.window_size = Size::new(1280.0, 800.0);
        let _ = app.tab_press(0);
        assert!(app.tab_drag.is_some_and(|d| d.merge_only));
        let start = Point::new(100.0, 30.0);
        let _ = app.tab_drag_move(start);
        let _ = app.tab_drag_move(Point::new(100.0, 300.0));
        assert!(app.tab_drag.is_some_and(|d| d.moved && d.detached));
        assert_eq!(app.tab_slots[0].width.to, 1.0);
        assert!(
            ui::tabs::view(
                app,
                app.window_size.width,
                app.top_chrome_layout_at(app.window_size.width)
            )
            .is_some(),
            "single title drag should show a card before leaving the source"
        );
        let _ = app.update(Message::Escape);
        assert!(app.tab_drag.is_none());

        let _ = app.tab_press(0);
        app.note_foreign_drag(dest, Point::new(10.0, 10.0));
        assert!(app.tab_drag.is_some_and(|d| d.merge_only && d.detached));
        let task = app.tab_drag_release();
        assert!(app.tab_drag.is_none());
        let mut stream = into_stream(task).expect("release output");
        let outputs = iced::futures::executor::block_on(async {
            let mut outputs = vec![];
            while let Some(action) = stream.next().await {
                if let Action::Output(m) = action {
                    outputs.push(m);
                }
            }
            outputs
        });
        assert!(outputs.iter().any(|m| matches!(m, Message::DropSingleTab { tab, to: Some(to) } if *tab == moving && *to == dest)));
        assert!(
            !outputs
                .iter()
                .any(|m| matches!(m, Message::DetachTab { .. }))
        );
        for m in outputs {
            let _ = host.update(HostMessage::Window(origin, m));
        }
        assert_eq!(host.locate(moving), Some(dest));
        assert!(host.opening.is_none());
    }

    #[test]
    fn merge_moves_every_other_window_and_keeps_duplicate_paths() {
        let (mut host, origin, second) = two_windows();
        let third = window::Id::unique();
        let (engine_waker, _woken) = mpsc::unbounded();
        let (third_app, _) =
            App::boot_window(Options::default(), third, false, engine_waker, Task::none());
        host.windows.insert(third, third_app);
        let kept = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        let first = host
            .windows
            .get_mut(&second)
            .unwrap()
            .bind_welcome_tab_for_test("a.pdf");
        let (second_tab, engine) =
            insert_marked_tab(host.windows.get_mut(&second).unwrap(), "b.pdf", 8);
        for slot in &mut host.windows.get_mut(&second).unwrap().tab_slots {
            slot.path = Some(PathBuf::from("same.pdf"));
        }
        let third_tab = host
            .windows
            .get_mut(&third)
            .unwrap()
            .bind_welcome_tab_for_test("c.pdf");
        host.sync_directory(origin);
        host.sync_directory(second);
        host.sync_directory(third);

        let _ = host.update(HostMessage::Window(origin, Message::MergeAllWindows));
        assert!(!host.windows.contains_key(&second));
        assert!(!host.windows.contains_key(&third));
        assert_eq!(host.windows[&origin].active_tab_id, Some(kept));
        let ids: Vec<_> = host.windows[&origin]
            .tab_slots
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, vec![kept, first, second_tab, third_tab]);
        assert_eq!(
            host.windows[&origin]
                .tab_slots
                .iter()
                .filter(|slot| slot.path.as_ref() == Some(&PathBuf::from("same.pdf")))
                .count(),
            2
        );
        let moved = host.windows[&origin].tab.get(second_tab).unwrap();
        assert!(moved.reading_suppressed);
        assert_eq!(moved.load_generation, 8);
        assert!(Arc::ptr_eq(&engine, &moved.active_flag));
        assert_eq!(host.sessions.locations[&second_tab].window, origin);
        assert_eq!(host.sessions.locations[&third_tab].window, origin);
        assert!(!host.windows[&origin].sibling_windows);
    }

    #[test]
    fn merge_rejects_a_stale_generation_without_moving() {
        let (mut host, origin, source) = two_windows();
        let kept = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        let first = host
            .windows
            .get_mut(&source)
            .unwrap()
            .bind_welcome_tab_for_test("a.pdf");
        let second_tab = host
            .windows
            .get_mut(&source)
            .unwrap()
            .bind_welcome_tab_for_test("b.pdf");
        host.sync_directory(origin);
        host.sync_directory(source);
        let order: Vec<_> = host.windows[&source]
            .tab_slots
            .iter()
            .map(|slot| slot.id)
            .collect();
        let mut plan = host.plan_merge(origin).expect("plan");
        plan.iter_mut()
            .find(|(tab, _, _)| *tab == second_tab)
            .unwrap()
            .2 += 1;

        let _ = host.commit_merge(origin, plan);
        assert!(host.windows.contains_key(&source));
        assert_eq!(
            host.windows[&source]
                .tab_slots
                .iter()
                .map(|slot| slot.id)
                .collect::<Vec<_>>(),
            order
        );
        assert_eq!(host.windows[&source].active_tab_id, Some(second_tab));
        assert_eq!(host.windows[&origin].active_tab_id, Some(kept));
        assert!(
            host.windows[&origin]
                .tab_slots
                .iter()
                .all(|slot| slot.id != first)
        );
        assert!(host.windows[&origin].toast.is_some());
        assert_eq!(host.sessions.locations[&first].window, source);
        assert_eq!(host.sessions.locations[&second_tab].window, source);
    }

    #[test]
    fn merge_from_the_drag_target_opens_the_next_tab_without_aborting() {
        let (mut host, origin, dest) = two_windows();
        let current = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("current.pdf");
        let lazy = tabs::TabSlot::active("lazy.pdf", Some(PathBuf::from("lazy.pdf")));
        let lazy_id = lazy.id;
        host.windows.get_mut(&origin).unwrap().tab_slots.push(lazy);
        let arriving = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("arrived.pdf");
        host.sync_directory(origin);
        host.sync_directory(dest);

        let _ = host.update(HostMessage::Window(dest, Message::MergeAllWindows));
        assert!(!host.windows.contains_key(&origin));
        assert!(host.windows[&dest].toast.is_none());
        assert_eq!(host.windows[&dest].active_tab_id, Some(arriving));
        let ids: Vec<_> = host.windows[&dest]
            .tab_slots
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, vec![arriving, current, lazy_id]);
        assert_eq!(host.sessions.locations[&current].window, dest);
        assert_eq!(host.sessions.locations[&lazy_id].window, dest);
    }

    #[test]
    fn merge_drops_a_leftover_slot_whose_session_already_moved() {
        let (mut host, origin, dest) = two_windows();
        let kept = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("kept.pdf");
        let moved = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("moved.pdf");
        let mut leftover = tabs::TabSlot::active("moved.pdf", Some(PathBuf::from("moved.pdf")));
        leftover.id = moved;
        leftover.width = Tween::new(0.0);
        host.windows
            .get_mut(&origin)
            .unwrap()
            .tab_slots
            .push(leftover);
        host.sync_directory(origin);
        host.sync_directory(dest);

        let _ = host.update(HostMessage::Window(dest, Message::MergeAllWindows));
        assert!(!host.windows.contains_key(&origin));
        assert!(host.windows[&dest].toast.is_none());
        assert_eq!(host.windows[&dest].active_tab_id, Some(moved));
        let ids: Vec<_> = host.windows[&dest]
            .tab_slots
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, vec![moved, kept]);
    }

    #[test]
    fn macos_menu_merge_all_windows_merges_into_focused_window() {
        let (mut host, origin, dest) = two_windows();
        let origin_tab = host
            .windows
            .get_mut(&origin)
            .unwrap()
            .bind_welcome_tab_for_test("origin.pdf");
        let dest_tab = host
            .windows
            .get_mut(&dest)
            .unwrap()
            .bind_welcome_tab_for_test("dest.pdf");
        host.windows.get_mut(&origin).unwrap().window_rt.focused = false;
        host.windows.get_mut(&dest).unwrap().window_rt.focused = true;
        host.sync_directory(origin);
        host.sync_directory(dest);

        // macOS native menu events arrive on the primary window's stream, but
        // should still merge sibling windows into whichever window is focused.
        let _ = host.update(HostMessage::Window(
            origin,
            Message::MenuCommand(macos_menu::MenuCommand::MergeAllWindows),
        ));
        assert!(!host.windows.contains_key(&origin));
        assert!(host.windows.contains_key(&dest));
        assert!(host.windows[&dest].toast.is_none());
        assert_eq!(host.windows[&dest].active_tab_id, Some(dest_tab));
        let ids: Vec<_> = host.windows[&dest]
            .tab_slots
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, vec![dest_tab, origin_tab]);
        assert!(!host.windows[&dest].sibling_windows);
    }
}
