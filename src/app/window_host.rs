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

#[derive(Debug, Clone)]
enum HostMessage {
    Window(window::Id, Message),
    Opened(window::Id, Result<window::Id, window::OpenError>),
    /// A session worker or print task queued events. The owner is resolved now.
    SessionsReady,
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

struct WindowHost {
    windows: HashMap<window::Id, App>,
    settings: window::Settings,
    opening: Option<OpeningWindow>,
    queued: VecDeque<QueuedOpen>,
    /// Window ids whose open was cancelled before the native result arrived.
    cancelled: HashSet<window::Id>,
    /// Empty window waiting for its first size event before a tab moves in.
    pending_transfer: Option<PendingTransfer>,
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
            let (id, open) = window::try_open(self.settings.clone());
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
            HostMessage::Window(id, Message::DetachTab(tab)) => self.begin_transfer(id, tab),
            HostMessage::Window(id, Message::CloseHostedWindow) => self.close(id),
            HostMessage::SessionsReady => self.deliver_engine_wake(),
            HostMessage::Window(id, message) => {
                let ready = matches!(message, Message::WindowSize(_));
                let task = self.windows.get_mut(&id).map_or_else(Task::none, |app| {
                    app.update(message)
                        .map(move |message| HostMessage::Window(id, message))
                });
                self.sync_directory(id);
                let commit = if ready {
                    self.commit_transfer(id)
                } else {
                    Task::none()
                };
                Task::batch([task, commit, self.expire_transfers()])
            }
        }
    }

    /// Delivers queued worker and print results to the window that currently
    /// holds the pending session, not the window that originally spawned it.
    fn deliver_engine_wake(&mut self) -> Task<HostMessage> {
        let pending: Vec<window::Id> = self
            .windows
            .iter()
            .filter(|(_, app)| app.has_pending_engine_events())
            .map(|(&id, _)| id)
            .collect();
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
                let _ = source.import_tab(slot, session);
            }
            self.sync_directory(from);
            return source_task.map(move |message| HostMessage::Window(from, message));
        };
        let dest_task = dest.import_tab(slot, session);
        self.sync_directory(from);
        self.sync_directory(to);
        Task::batch([
            source_task.map(move |message| HostMessage::Window(from, message)),
            dest_task.map(move |message| HostMessage::Window(to, message)),
        ])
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
        tasks.push(if self.windows.is_empty() {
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

pub(super) fn run(options: Options) -> iced::Result {
    let saved = crate::preferences::load_window_preferences();
    let settings = window::Settings {
        size: options
            .window_size
            .unwrap_or_else(|| Size::new(saved.width, saved.height)),
        min_size: Some(Size::new(560.0, 380.0)),
        visible: !cfg!(windows),
        decorations: cfg!(target_os = "macos"),
        transparent: false,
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
        default_text_size: ui::theme::TEXT.into(),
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
        let _ = source.import_loaded_tab(slot, session);
        let mut host = WindowHost {
            windows: HashMap::from([(origin, source)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
            cancelled: HashSet::new(),
            pending_transfer: None,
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

        let _ = host.update(HostMessage::Window(origin, Message::DetachTab(moving)));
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

        let _ = host.update(HostMessage::Window(origin, Message::DetachTab(moving)));
        let opening = host.opening.as_ref().unwrap().id;
        let _ = host.update(HostMessage::Opened(opening, Ok(opening)));
        assert!(still_there(&host));
        assert!(host.pending_transfer.is_some());
        let _ = host.update(HostMessage::Window(opening, Message::CloseHostedWindow));
        assert!(still_there(&host));
        assert!(host.pending_transfer.is_none());
        assert!(!host.windows.contains_key(&opening));

        let _ = host.update(HostMessage::Window(origin, Message::DetachTab(moving)));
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

        let _ = host.update(HostMessage::Window(origin, Message::DetachTab(moving)));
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
}
