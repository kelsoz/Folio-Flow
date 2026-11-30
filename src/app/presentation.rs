use std::time::{Duration, Instant};

use iced::Task;
use iced::keyboard::{self, Key, key::Named};
#[cfg(not(target_os = "macos"))]
use iced::window;

use crate::motion::Tween;
use crate::reading::Position;

use super::navigation;
use super::{App, Message, ViewMode};

pub(super) const PRESENTATION_CURSOR_IDLE: Duration = Duration::from_secs(3);
pub(super) const PRESENTATION_CURSOR_SETTLE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone)]
struct Restore {
    view_mode: ViewMode,
    immersive: bool,
    reading: Position,
}

pub(super) struct Session {
    restore: Restore,
    pub(super) cursor_visible: bool,
    pub(super) mouse_since: Option<Instant>,
}

impl App {
    pub(super) fn presentation_cursor_visible(&self) -> bool {
        self.presentation
            .as_ref()
            .is_some_and(|session| session.cursor_visible)
    }

    pub(super) fn start_presentation(&mut self, from_current: bool) -> Task<Message> {
        if self.presenting() || self.dialog.is_some() || self.document().is_none() {
            return Task::none();
        }

        let destination = if from_current {
            match self.view_mode {
                ViewMode::Reader => navigation::Destination::LoadedSlot {
                    page: self.current_page(),
                    top: None,
                },
                ViewMode::Organizer => match self.organizer.focused() {
                    Some(source) if self.viewer_slot(source).is_some() => {
                        navigation::Destination::Source(source)
                    }
                    _ => navigation::Destination::LoadedSlot {
                        page: self.current_page(),
                        top: None,
                    },
                },
            }
        } else {
            navigation::Destination::LoadedSlot { page: 0, top: None }
        };
        let restore = Restore {
            view_mode: self.view_mode,
            immersive: self.immersive,
            reading: self.viewer.reading_position(),
        };

        self.presentation = Some(Session {
            restore,
            cursor_visible: false,
            mouse_since: Some(Instant::now()),
        });
        #[cfg(windows)]
        super::native_window::set_frame_resize_enabled(false);
        super::native_window::set_grabbing_cursor(false);
        self.cancel_sidebar_resize();
        self.immersive = true;
        self.view_mode = ViewMode::Reader;
        self.view_transition = None;
        self.more_open = false;
        self.toolbar_hover_control = None;
        self.toolbar_hover_amount = Tween::new(0.0);
        self.viewer.stop_scroll();
        self.viewer.set_presenting(true);
        self.viewer.set_cursor_hidden(true);
        self.viewer.set_double_page(false);
        self.viewer.set_viewport(self.window_size);
        self.navigate(navigation::Request {
            destination,
            effect: navigation::Effect::Present,
            record: false,
        });
        self.refresh_page_input();
        self.sync();

        #[cfg(target_os = "macos")]
        {
            self.presentation_fade = Tween::new(1.0);
            self.presentation_fade
                .retarget(0.0, Duration::from_millis(240));
            super::native_window::enter_macos_presentation_task()
        }
        #[cfg(not(target_os = "macos"))]
        {
            window::oldest()
                .and_then(|id| window::set_mode::<Message>(id, window::Mode::Fullscreen))
                .discard()
        }
    }

    pub(super) fn stop_presentation(&mut self) -> Task<Message> {
        let Some(session) = self.presentation.take() else {
            return Task::none();
        };
        let page = self.current_page();
        let mut reading = session.restore.reading;
        reading.page = page;
        reading.top = 0.0;

        self.viewer.set_presenting(false);
        self.viewer.set_cursor_hidden(false);
        self.viewer.stop_scroll();
        self.immersive = session.restore.immersive;
        self.view_mode = session.restore.view_mode;
        self.viewer.set_double_page(reading.double);
        self.viewer.set_viewport(if self.immersive {
            self.window_size
        } else {
            self.page_view_size_at(self.window_size)
        });
        self.viewer.restore_reading_position(&reading);
        if session.restore.view_mode == ViewMode::Organizer {
            let source = self.viewer_source(page);
            self.organizer
                .select(source, keyboard::Modifiers::default(), &self.order);
            self.organizer
                .reveal_source(source, self.viewer.page_count(), &self.order);
        }
        self.refresh_page_input();
        self.sync();
        #[cfg(windows)]
        super::native_window::set_frame_resize_enabled(true);

        let revision = self.next_window_state_revision();
        #[cfg(target_os = "macos")]
        {
            self.presentation_fade = Tween::new(0.65);
            self.presentation_fade
                .retarget(0.0, Duration::from_millis(180));
            super::native_window::exit_macos_presentation_task()
                .chain(super::maximized_state_task(revision))
        }
        #[cfg(not(target_os = "macos"))]
        {
            window::oldest()
                .and_then(|id| window::set_mode::<Message>(id, window::Mode::Windowed))
                .then(move |_| super::maximized_state_task(revision))
        }
    }

    pub(super) fn presentation_step(&mut self, direction: i32) -> Task<Message> {
        let count = self.viewer.page_count();
        if count == 0 {
            return Task::none();
        }
        let page =
            (self.current_page() as i64 + direction as i64).clamp(0, count as i64 - 1) as u32;
        self.navigate(navigation::Request {
            destination: navigation::Destination::LoadedSlot { page, top: None },
            effect: navigation::Effect::Present,
            record: false,
        });
        self.refresh_page_input();
        self.sync();
        Task::none()
    }

    pub(super) fn presentation_key_pressed(
        &mut self,
        key: Key,
        modifiers: keyboard::Modifiers,
    ) -> Task<Message> {
        match key.as_ref() {
            Key::Named(Named::ArrowRight)
            | Key::Named(Named::ArrowDown)
            | Key::Named(Named::PageDown) => self.presentation_step(1),
            Key::Named(Named::ArrowLeft)
            | Key::Named(Named::ArrowUp)
            | Key::Named(Named::PageUp) => self.presentation_step(-1),
            Key::Named(Named::Space) if modifiers.shift() => self.presentation_step(-1),
            Key::Named(Named::Space) => self.presentation_step(1),
            Key::Named(Named::Home) => {
                self.navigate(navigation::Request {
                    destination: navigation::Destination::LoadedSlot { page: 0, top: None },
                    effect: navigation::Effect::Present,
                    record: false,
                });
                Task::none()
            }
            Key::Named(Named::End) => {
                self.navigate(navigation::Request {
                    destination: navigation::Destination::LoadedSlot {
                        page: self.viewer.page_count().saturating_sub(1),
                        top: None,
                    },
                    effect: navigation::Effect::Present,
                    record: false,
                });
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub(super) fn presentation_mouse_moved(&mut self) {
        let Some(session) = &mut self.presentation else {
            return;
        };
        if !session
            .mouse_since
            .is_some_and(|since| since.elapsed() < PRESENTATION_CURSOR_SETTLE)
        {
            session.cursor_visible = true;
            session.mouse_since = Some(Instant::now());
            self.viewer.set_cursor_hidden(false);
        }
    }

    pub(super) fn reset_presentation_cursor(&mut self) {
        let Some(session) = &mut self.presentation else {
            return;
        };
        session.cursor_visible = false;
        session.mouse_since = Some(Instant::now());
        self.viewer.set_cursor_hidden(true);
    }

    pub(super) fn presentation_cursor_tick(&mut self, now: Instant) {
        let Some(session) = &mut self.presentation else {
            return;
        };
        if session.cursor_visible
            && session
                .mouse_since
                .is_some_and(|since| now.duration_since(since) >= PRESENTATION_CURSOR_IDLE)
        {
            session.cursor_visible = false;
            session.mouse_since = None;
            self.viewer.set_cursor_hidden(true);
        }
    }
}
