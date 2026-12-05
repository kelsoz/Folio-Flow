//! Owns native window creation and dispatch. Each app still owns its tab
//! registry until live-session transfer is wired through the host.
use super::*;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone)]
enum HostMessage {
    Window(window::Id, Message),
    Opened(window::Id, Result<window::Id, window::OpenError>),
}

struct OpeningWindow {
    id: window::Id,
    origin: window::Id,
    options: Options,
}

struct WindowHost {
    windows: HashMap<window::Id, App>,
    settings: window::Settings,
    opening: Option<OpeningWindow>,
    queued: VecDeque<(window::Id, PathBuf)>,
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
            queued.extend(options.extra_files.drain(..).map(|path| (id, path)));
        }
        let (app, boot) = App::boot_window(options, id, true);
        (
            Self {
                windows: HashMap::from([(id, app)]),
                settings,
                opening: None,
                queued,
            },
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
        )
    }

    fn ready(id: window::Id) -> Task<HostMessage> {
        window::size(id).map(move |size| HostMessage::Window(id, Message::WindowSize(size)))
    }

    fn open_next(&mut self) -> Task<HostMessage> {
        if self.opening.is_some() {
            return Task::none();
        }
        while let Some((origin, path)) = self.queued.pop_front() {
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
            let (id, open) = window::try_open(self.settings.clone());
            self.opening = Some(OpeningWindow {
                id,
                origin,
                options,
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
            HostMessage::Opened(id, result) => self.finish_opening(id, result),
            HostMessage::Window(id, Message::OpenHostedWindow(path)) => {
                self.queued.push_back((id, path));
                self.open_next()
            }
            HostMessage::Window(id, Message::CloseHostedWindow) => self.close(id),
            HostMessage::Window(id, message) => {
                self.windows.get_mut(&id).map_or_else(Task::none, |app| {
                    app.update(message)
                        .map(move |message| HostMessage::Window(id, message))
                })
            }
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
                let (app, boot) = App::boot_window(pending.options, opened, false);
                self.windows.insert(opened, app);
                Task::batch([
                    Self::ready(opened),
                    boot.map(move |message| HostMessage::Window(opened, message)),
                ])
            }
            Ok(opened) => window::close(opened),
            Err(error) => {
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
        let Some(app) = self.windows.remove(&id) else {
            return Task::none();
        };
        if app.window_rt.process_entry {
            crate::instance::unregister_current_window();
        }
        if self.windows.is_empty() {
            // Exit with the last native window still registered. Closing it
            // first can leave the daemon with no window to wake the loop.
            iced::exit()
        } else {
            window::close(id)
        }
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
        let (mut app, _) = App::boot_window(Options::default(), origin, true);
        app.tab.page_input = "17".into();
        let mut host = WindowHost {
            windows: HashMap::from([(origin, app)]),
            settings: window::Settings::default(),
            opening: None,
            queued: VecDeque::new(),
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
}
