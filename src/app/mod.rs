//! Application state and the message loop.

pub(crate) mod bookmarks;
mod document;
mod events;
mod file_dialog;
pub(crate) mod macos_menu;
pub(crate) mod native_window;
pub(crate) mod navigation;
mod page_clipboard;
mod presentation;
mod shortcuts;
pub(crate) mod tabs;
#[cfg(test)]
mod tests;
mod types;
mod update;
mod window_host;

use types::{
    AsyncJobs, InteractionState, LeaveAction, PendingEdit, PendingJob, PendingPrint, ToolbarHover,
    UndoEntry, WindowRuntime,
};
pub(crate) use types::{EditAnimation, EditKind, Opening, PageEditAnimation};
pub use types::{
    Find, FindMessage, LeaveChoice, Message, Once, Options, Toast, ToastAction, Tone,
    ToolbarControl, ViewMode, WindowAction,
};

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, Key, key::Named};
use iced::window;
use iced::{Element, Point, Rectangle, Size, Subscription, Task};

use crate::annotation::geometry::PageView;
use crate::annotation::interaction::{PageHit, PointerMods};
use crate::annotation::state::make_page_hit;
use crate::annotation::{AnnotationMessage, AnnotationState, tool::ToolId};
use crate::engine::{self, DocInfo, JobKind, Target, print};
use crate::i18n::Language;
use crate::motion::{Motion, Tween};
use crate::preferences::{
    AccentStyle, DefaultLayout, DefaultZoom, FontRendering, HiddenPreferences, ReadingDefaults,
    ThemeMode, WheelBehavior,
};
use crate::trace;
use crate::ui::order::{EditHistory, EditState, PageOrder};
use crate::ui::theme::{self, Palette};
use crate::ui::viewer::{Fit, Interaction, Viewer};
use crate::ui::{self, dialog, file_drop, icon, organizer, sidebar};
use crate::web;

pub struct App {
    /// Shared channel used by every tab's [`Engine`] to wake the Iced loop.
    waker: mpsc::UnboundedSender<()>,
    /// Global channel receiving progress/completion events from detached `"pdf-print"` threads.
    print_events: std::sync::mpsc::Receiver<engine::PrintEvent>,
    print_events_tx: std::sync::mpsc::Sender<engine::PrintEvent>,
    print_pending: Arc<AtomicBool>,
    /// Loaded sessions and the welcome view.
    pub(crate) tab: tabs::TabSessions,
    pub(crate) window_size: Size,
    pub(crate) view_transition: Option<ui::transition::Transition>,
    pub sidebar: sidebar::State,
    gesture: InteractionState,
    pdf_layout_before_image: Option<(bool, bool)>,
    pub palette: Palette,
    pub(crate) chrome_style: theme::ChromeStyle,
    pub hidden: HiddenPreferences,
    /// DirectComposition / VRR compatibility that this process started with.
    pub vrr_compat_active: bool,
    /// Desired local storage mode, including a pending restart.
    pub portable_mode_requested: bool,
    pub theme_mode: ThemeMode,
    system_theme_light: Option<bool>,
    pub language: Language,
    pub motion: Motion,
    pub immersive: bool,
    presentation: Option<presentation::Session>,
    hover: ToolbarHover,
    pub window_maximized: bool,
    pub(crate) always_on_top: bool,
    window_rt: WindowRuntime,
    pub toast: Option<Toast>,
    pub more_open: bool,
    pub recent_menu_open: bool,
    packing_tab: Option<tabs::TabId>,
    pub can_merge_windows: bool,
    /// True when this process already has another window. The host updates it.
    pub(crate) sibling_windows: bool,
    pub recent_files: Vec<PathBuf>,
    /// Welcome documents kept in front of the recent list. They are not evicted
    /// by new history and cannot be removed until they are unpinned.
    pub pinned_files: Vec<PathBuf>,
    /// Welcome card currently under the pointer. Its corner buttons are hidden
    /// otherwise, except a pinned document keeps its pin visible.
    pub(crate) recent_hover: Option<PathBuf>,
    /// Which sentence `assets/welcome-tips.json` is showing.
    pub(crate) welcome_tip: usize,
    /// Tabs closed in this window, oldest first. Ctrl+Shift+T reopens the newest.
    pub(crate) closed_tabs: Vec<PathBuf>,
    /// Documents that were open when the app last quit. The welcome button reopens these.
    pub(crate) last_session_tabs: Vec<PathBuf>,
    pub remember_reading: bool,
    reading_defaults: ReadingDefaults,
    pub open_in_tabs: bool,
    pub single_page_wheel: crate::preferences::WheelBehavior,
    pub left_button: crate::preferences::LeftButtonHabit,
    reading_store: crate::reading::Store,
    reading_path: Option<PathBuf>,
    export_prefs: Option<crate::preferences::ExportPreferences>,
    #[cfg(windows)]
    print_prefs: Option<crate::preferences::PrintPreferences>,
    pub external_drop: file_drop::State,
    pub(crate) clone_drag_slot: Option<(file_drop::Zone, u32)>,
    pub dialog: Option<dialog::State>,
    pub dialog_motion: Tween,
    pub presentation_fade: Tween,
    jobs: AsyncJobs,
    pub(crate) edit_animation: Option<EditAnimation>,
    sidebar_animating: bool,
    organizer_animating: bool,
    modifiers: keyboard::Modifiers,
    options: Options,
    probe: DevProbe,
    /// Tab bar entries in window display order.
    pub(crate) tab_slots: Vec<tabs::TabSlot>,
    /// Identity of the currently active tab in [`Self::tab_slots`].
    pub(crate) active_tab_id: Option<tabs::TabId>,
    pub(crate) tab_scroll_x: f32,
    /// Monotonic counter used to keep the most recently used dormant tabs warm
    /// while trimming decoded tile caches on older dormant tabs.
    pub(crate) tab_activation_seq: u64,
    /// Identity of the tab currently under the pointer (drives the left `×` button & divider hiding).
    pub(crate) hovered_tab: Option<tabs::TabId>,
    /// Last pointer position over the tab strip, in window coordinates.
    /// A closing tab slides the next one under a stationary cursor. Iced does not
    /// emit enter or exit for that move, so the close button is re-armed from here.
    pub(crate) tab_pointer: Option<Point>,
    /// Active drag-to-tear-off gesture on the tab bar.
    pub(crate) tab_drag: Option<tabs::TabDrag>,
}

/// Time window within which consecutive OS `FileDropped` events are treated as
/// a single multi-file drop batch.
const DROP_BATCH_WINDOW: Duration = Duration::from_millis(400);

/// The size the window opens at, in logical pixels.
const WINDOW: Size = Size::new(1360.0, 870.0);

/// Distance the scroll test moves per frame, in logical pixels.
const SCROLL_TEST_STEP: f32 = 30.0;

/// How long the scroll test waits after scrolling before it reports the
/// memory in use at rest.
const SCROLL_TEST_REST: Duration = Duration::from_secs(5);

/// A scroll test in progress.
struct ScrollTest {
    last: Instant,
    /// Milliseconds between frames.
    intervals: Vec<f32>,
    /// Whether tiles in view are missing right now.
    missing: bool,
    /// Frames drawn while they were.
    incomplete: u32,
}

/// Diagnostic screenshot and scroll-benchmark probe state.
#[derive(Default)]
struct DevProbe {
    /// Counts request calculations, including ones deduplicated before dispatch.
    #[cfg(test)]
    sync_count: usize,
    /// Frames to wait before taking the requested screenshot.
    screenshot_countdown: Option<u8>,
    scroll_test: Option<ScrollTest>,
    /// When the scroll test finished scrolling.
    resting_since: Option<Instant>,
}

impl App {
    #[cfg(test)]
    pub fn boot(options: Options) -> (Self, Task<Message>) {
        let (waker, woken) = mpsc::unbounded();
        Self::boot_window(
            options,
            window::Id::unique(),
            true,
            waker,
            Task::stream(woken.map(|()| Message::Engine)),
        )
    }

    fn boot_window(
        options: Options,
        target: window::Id,
        process_entry: bool,
        waker: mpsc::UnboundedSender<()>,
        engine_stream: Task<Message>,
    ) -> (Self, Task<Message>) {
        // Events are queued here and taken in a batch; the stream only
        // carries the news that there are some. A burst of tiles is then one
        // update of the interface rather than one each.
        let (print_events_tx, print_events) = std::sync::mpsc::channel();
        let print_pending = Arc::new(AtomicBool::new(false));

        let language = if cfg!(test) {
            Language::Zh
        } else {
            crate::i18n::current()
        };

        let theme_mode = if options.light {
            ThemeMode::Light
        } else if cfg!(test) {
            ThemeMode::Dark
        } else {
            crate::preferences::load_theme()
        };
        let system_theme_light = if cfg!(test) {
            None
        } else {
            crate::preferences::system_is_light()
        };
        let hidden = if cfg!(test) {
            HiddenPreferences::default()
        } else {
            crate::preferences::load_hidden_preferences()
        };
        let runtime =
            tabs::spawn_engine_for_tab(&waker, hidden.font_rendering == FontRendering::Sharp);
        let chrome_style = options
            .chrome
            .or(hidden.chrome)
            .unwrap_or_else(theme::ChromeStyle::platform_default);
        let palette = resolve_palette(theme_mode, system_theme_light, chrome_style, hidden.accent);
        let mut viewer = Viewer::default();
        viewer.set_wheel_zoom_default(hidden.wheel_behavior == WheelBehavior::Zoom);
        viewer.set_high_zoom(hidden.high_zoom);
        viewer.set_scroll_inertia(hidden.scroll_inertia);
        viewer.set_page_night_mode(hidden.page_night_mode && palette.is_dark);
        let vrr_compat_active = if cfg!(test) {
            hidden.vrr_compat
        } else {
            crate::preferences::windows_direct_composition_for(hidden.vrr_compat)
        };
        let portable_mode_requested = !cfg!(test) && crate::preferences::portable_mode_requested();
        let demo_tabs = if options.demo_tabs {
            vec![
                tabs::TabSlot::demo("未命名.pdf", false),
                tabs::TabSlot::demo("王宠《游包山集》(A4 打印) 2.pdf", false),
                tabs::TabSlot::demo(
                    "Folio Flow 2026 年度产品架构设计说明书（终稿修订版）.pdf",
                    true,
                ),
            ]
        } else {
            Vec::new()
        };
        let saved_window = if cfg!(test) {
            crate::preferences::WindowPreferences::default()
        } else {
            crate::preferences::load_window_preferences()
        };
        let pending_initial_maximize_until =
            (!cfg!(test) && options.window_size.is_none() && saved_window.maximized)
                .then(|| Instant::now() + Duration::from_secs(2));
        let initial_window_size = options
            .window_size
            .unwrap_or_else(|| Size::new(saved_window.width, saved_window.height));
        let mut app = Self {
            waker,
            print_events,
            print_events_tx,
            print_pending,
            tab: tabs::TabSessions::new(tabs::TabSession::fresh(
                runtime,
                viewer,
                sidebar::Tab::Pages,
                true,
            )),
            window_size: initial_window_size,
            view_transition: None,
            sidebar: sidebar::State::default(),
            gesture: InteractionState::default(),
            pdf_layout_before_image: None,
            palette,
            chrome_style,
            hidden,
            vrr_compat_active,
            portable_mode_requested,
            theme_mode,
            system_theme_light,
            language,
            motion: Motion::default(),
            immersive: false,
            presentation: None,
            hover: ToolbarHover::new(),
            window_maximized: false,
            always_on_top: false,
            window_rt: WindowRuntime {
                id: target,
                process_entry,
                state_revision: 0,
                saved: saved_window,
                pending_initial_maximize_until,
                prefs_save_at: None,
                shown: !cfg!(windows) || cfg!(test),
                focused: true,
                bring_to_front_on_ready: options.new_window,
                last_menu_state: None,
            },
            toast: None,
            more_open: false,
            recent_menu_open: false,
            packing_tab: None,
            can_merge_windows: false,
            sibling_windows: false,
            recent_files: if cfg!(test) {
                Vec::new()
            } else {
                crate::preferences::load_recent_files()
            },
            pinned_files: if cfg!(test) {
                Vec::new()
            } else {
                crate::preferences::load_pinned_files()
            },
            recent_hover: None,
            welcome_tip: 0,
            closed_tabs: Vec::new(),
            last_session_tabs: if cfg!(test) {
                Vec::new()
            } else {
                crate::preferences::load_quit_tabs()
            },
            remember_reading: !cfg!(test) && crate::preferences::load_remember(),
            reading_defaults: if cfg!(test) {
                ReadingDefaults::default()
            } else {
                crate::preferences::load_reading_defaults()
            },
            open_in_tabs: cfg!(test) || crate::preferences::load_open_in_tabs(),
            single_page_wheel: if cfg!(test) {
                crate::preferences::WheelBehavior::Scroll
            } else {
                crate::preferences::load_single_page_wheel()
            },
            left_button: if cfg!(test) {
                crate::preferences::LeftButtonHabit::Select
            } else {
                crate::preferences::load_left_button()
            },
            reading_store: crate::reading::Store::default(),
            reading_path: if cfg!(test) {
                None
            } else {
                crate::preferences::directory().map(|p| p.join("reading.json"))
            },
            export_prefs: None,
            #[cfg(windows)]
            print_prefs: None,
            external_drop: file_drop::State::default(),
            clone_drag_slot: None,
            dialog: None,
            dialog_motion: Tween::new(0.0),
            presentation_fade: Tween::new(0.0),
            jobs: AsyncJobs::default(),
            edit_animation: None,
            sidebar_animating: false,
            organizer_animating: false,
            modifiers: keyboard::Modifiers::default(),
            options,
            probe: DevProbe::default(),
            active_tab_id: demo_tabs.first().map(|slot| slot.id),
            tab_slots: demo_tabs,
            tab_scroll_x: 0.0,
            tab_activation_seq: 0,
            hovered_tab: None,
            tab_pointer: None,
            tab_drag: None,
        };

        crate::preferences::drop_pinned_from_recent(&mut app.recent_files, &app.pinned_files);

        if process_entry && !cfg!(test) {
            crate::instance::register_current_window();
        }

        trace::mark("boot");

        // The window does not exist yet, but where the page view will be in
        // it is known. Assuming that much lets the engine render the first
        // screen while the graphics device is still starting; if the guess
        // is off, the view corrects it when it is first laid out.
        if let Some(scale_factor) = app.options.scale_factor {
            app.tab.viewer.set_scale_factor(scale_factor);
            icon::set_scale_factor(scale_factor);
        }

        app.sidebar.open = !matches!(app.options.sidebar.as_deref(), Some("hidden"));
        if !cfg!(test) && app.options.screenshot.is_none() && app.options.scroll_test.is_none() {
            app.sidebar.width = crate::preferences::load_sidebar_width();
        }
        app.tab.reader_sidebar_open = app.sidebar.open;
        app.motion.sidebar = crate::motion::Spring::new(if app.sidebar.open { 1.0 } else { 0.0 });

        let window_size = app.options.window_size.unwrap_or(WINDOW);
        let top_layout = app.top_chrome_layout_at(window_size.width);
        let view = app.page_view_size_at(window_size);

        // Frosted top-bar backdrop is kept off for now; it can be wired to a
        // dedicated Settings toggle later.
        app.tab.viewer.set_frosted_backdrop(false);
        app.tab.viewer.set_viewport(view);
        app.sidebar.height = (window_size.height
            - top_layout.sidebar_top
            - theme::sidebar_bottom_for(app.chrome_style)
            - sidebar::header_height(app.chrome_style)
            - sidebar::footer_height())
        .max(0.0);
        app.tab.view_mode = if app.options.organizer {
            ViewMode::Organizer
        } else {
            ViewMode::Reader
        };
        if app.tab.view_mode == ViewMode::Organizer {
            app.sidebar.open = false;
            app.motion.sidebar = crate::motion::Spring::new(0.0);
        }
        // Nothing is open yet, so the sidebar would only show an empty list.
        // `reader_sidebar_open` still remembers whether the next document should bring it back.
        if app.options.file.is_none() {
            app.sidebar.open = false;
            app.motion.sidebar = crate::motion::Spring::new(0.0);
        }

        if let Some(path) = app.options.file.clone() {
            app.open(path);
        } else if app.options.screenshot.is_some() {
            app.probe.screenshot_countdown = Some(3);
        }

        let (activate_tx, activate_rx) = mpsc::unbounded();
        if process_entry && !cfg!(test) {
            crate::instance::install_activation_sink(Box::new(move |command| {
                let _ = activate_tx.unbounded_send(command);
            }));
        }
        let activations = Task::stream(activate_rx.map(Message::ExternalActivate));
        let inbox = if process_entry && !cfg!(test) {
            let (inbox_tx, inbox_rx) = mpsc::unbounded();
            crate::instance::install_inbox_listener(Box::new(move || {
                let _ = inbox_tx.unbounded_send(());
            }));
            Task::stream(inbox_rx.map(|_| Message::ExternalInbox))
        } else {
            Task::none()
        };
        let menu_events = if process_entry && cfg!(target_os = "macos") && !cfg!(test) {
            let (menu_tx, menu_rx) = mpsc::unbounded();
            macos_menu::install_sink(Box::new(move |command| {
                let _ = menu_tx.unbounded_send(command);
            }));
            Task::stream(menu_rx.map(Message::MenuCommand))
        } else {
            Task::none()
        };
        let open_file_events = if process_entry && cfg!(target_os = "macos") && !cfg!(test) {
            let (open_tx, open_rx) = mpsc::unbounded();
            macos_menu::install_open_file_handler(Box::new(move |path| {
                let _ = open_tx.unbounded_send(path);
            }));
            Task::stream(open_rx.map(Message::OpenExternal))
        } else {
            Task::none()
        };
        let trackpad_events = if process_entry && cfg!(target_os = "macos") && !cfg!(test) {
            let (trackpad_tx, trackpad_rx) = mpsc::unbounded();
            native_window::install_trackpad_sink(Box::new(move |gesture| {
                let _ = trackpad_tx.unbounded_send(gesture);
            }));
            Task::stream(trackpad_rx.map(Message::TrackpadGesture))
        } else {
            Task::none()
        };
        let scale = window::scale_factor(target).map(Message::ScaleFactor);
        let maximized = maximized_state_task(target, app.window_rt.state_revision);
        let system_theme = if !cfg!(test) && app.theme_mode == ThemeMode::System {
            iced::system::theme().map(Message::SystemThemeChanged)
        } else {
            Task::none()
        };

        let extra_files = std::mem::take(&mut app.options.extra_files);
        if !extra_files.is_empty() && !app.options.demo_tabs {
            for path in extra_files {
                app.open_in_background_tab(path);
            }
        }
        if process_entry && !cfg!(test) && !app.options.demo_tabs {
            for path in crate::instance::take_pending_open_requests() {
                app.open_in_background_tab(path);
            }
        }
        let restore_maximized = if app.window_rt.pending_initial_maximize_until.is_some() {
            native_window::maximize_on_boot_task(target)
        } else {
            Task::none()
        };
        let bring_to_front = if app.options.new_window {
            native_window::activate_foreground_task(target)
        } else {
            Task::none()
        };

        (
            app,
            Task::batch([
                engine_stream,
                activations,
                inbox,
                menu_events,
                open_file_events,
                trackpad_events,
                scale,
                maximized,
                restore_maximized,
                system_theme,
                bring_to_front,
            ]),
        )
    }

    pub fn title(&self) -> String {
        match self.tab.viewer.document() {
            Some(doc) => match window_document_name(&doc.path) {
                Some(name) => format!(
                    "{}{name} — Folio Flow",
                    if self.is_dirty() { "● " } else { "" }
                ),
                None => "Folio Flow".into(),
            },
            None => "Folio Flow".into(),
        }
    }
}

/// File name shown in the OS window and taskbar. PDF metadata titles are
/// ignored: exports often store `about:blank`, 「未标题」, or an internal name
/// that does not match the file the user opened.
fn window_document_name(path: &std::path::Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

impl App {
    pub fn theme(&self) -> iced::Theme {
        self.palette.iced(self.language)
    }

    pub fn presenting(&self) -> bool {
        self.presentation.is_some()
    }

    pub(crate) fn sidebar_resizing(&self) -> bool {
        self.gesture.sidebar_resize_origin.is_some()
    }

    fn normalize_sidebar_width(&self, requested: f32) -> Option<f32> {
        if !requested.is_finite() {
            return None;
        }
        let (min, max) = theme::sidebar_width_bounds(self.window_size.width);
        let clamped = requested.clamp(min, max);
        (clamped > min + 1.0).then_some(clamped.round())
    }

    pub(crate) fn secondary_toolbar_height(&self) -> f32 {
        if self.chrome_style == theme::ChromeStyle::MacOs && self.should_show_tab_bar() {
            theme::TAB_BAR_HEIGHT
        } else {
            0.0
        }
    }

    pub(crate) fn top_chrome_layout_at(&self, width: f32) -> theme::TopChromeLayout {
        theme::top_chrome_layout(self.chrome_style, width, self.secondary_toolbar_height())
    }

    #[allow(dead_code)]
    pub(crate) fn top_chrome_layout(&self) -> theme::TopChromeLayout {
        self.top_chrome_layout_at(self.window_size.width)
    }

    pub(crate) fn reader_insets_at(&self, width: f32) -> iced::Padding {
        theme::reader_insets_with_top(
            self.chrome_style,
            width,
            self.motion.sidebar.value,
            self.sidebar.width,
            self.top_chrome_layout_at(width),
        )
    }

    pub(crate) fn page_view_size_at(&self, window: Size) -> Size {
        let insets = self.reader_insets_at(window.width);
        Size::new(
            (window.width - insets.left - insets.right).max(1.0),
            (window.height - insets.top - insets.bottom).max(1.0),
        )
    }

    fn sync_reader_viewport(&mut self) {
        if !self.immersive && !self.presenting() && self.tab.view_mode == ViewMode::Reader {
            let view = self.page_view_size_at(self.window_size);
            self.tab.viewer.set_viewport(view);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.tab.edits.can_undo() || self.tab.annotation.can_undo() || self.tab.bookmarks.dirty()
    }

    pub fn can_redo(&self) -> bool {
        self.tab.edits.can_redo() || self.tab.annotation.can_redo() || self.tab.bookmarks.can_redo()
    }

    fn record_annotation_undo(&mut self) {
        self.tab.undo_timeline.push(UndoEntry::Annotation);
        self.tab.redo_timeline.clear();
        self.tab.edits.clear_redo();
        self.tab.bookmarks.clear_redo();
    }

    fn record_page_edit_undo(&mut self) {
        self.tab.undo_timeline.push(UndoEntry::PageEdit);
        self.tab.redo_timeline.clear();
        self.tab.annotation.clear_redo();
        self.tab.bookmarks.clear_redo();
    }

    fn perform_undo(&mut self) {
        while let Some(entry) = self.tab.undo_timeline.pop() {
            match entry {
                UndoEntry::Bookmark if self.tab.bookmarks.undo() => {
                    self.tab.redo_timeline.push(UndoEntry::Bookmark);
                    self.refresh_bookmarks();
                    self.sync_active_tab_slot();
                    return;
                }
                UndoEntry::Annotation if self.tab.annotation.can_undo() => {
                    if self.tab.annotation.undo() {
                        self.tab.redo_timeline.push(UndoEntry::Annotation);
                    }
                    return;
                }
                UndoEntry::PageEdit if self.tab.edits.can_undo() => {
                    if self.undo_edit() {
                        self.tab.redo_timeline.push(UndoEntry::PageEdit);
                    } else {
                        self.tab.undo_timeline.push(UndoEntry::PageEdit);
                    }
                    return;
                }
                _ => continue,
            }
        }
        if self.tab.annotation.can_undo() {
            if self.tab.annotation.undo() {
                self.tab.redo_timeline.push(UndoEntry::Annotation);
            }
        } else if self.tab.edits.can_undo() && self.undo_edit() {
            self.tab.redo_timeline.push(UndoEntry::PageEdit);
        }
    }

    fn perform_redo(&mut self) {
        while let Some(entry) = self.tab.redo_timeline.pop() {
            match entry {
                UndoEntry::Bookmark if self.tab.bookmarks.redo() => {
                    self.tab.undo_timeline.push(UndoEntry::Bookmark);
                    self.refresh_bookmarks();
                    self.sync_active_tab_slot();
                    return;
                }
                UndoEntry::Annotation if self.tab.annotation.can_redo() => {
                    if self.tab.annotation.redo() {
                        self.tab.undo_timeline.push(UndoEntry::Annotation);
                    }
                    return;
                }
                UndoEntry::PageEdit if self.tab.edits.can_redo() => {
                    if self.redo_edit() {
                        self.tab.undo_timeline.push(UndoEntry::PageEdit);
                    } else {
                        self.tab.redo_timeline.push(UndoEntry::PageEdit);
                    }
                    return;
                }
                _ => continue,
            }
        }
        if self.tab.annotation.can_redo() {
            if self.tab.annotation.redo() {
                self.tab.undo_timeline.push(UndoEntry::Annotation);
            }
        } else if self.tab.edits.can_redo() && self.redo_edit() {
            self.tab.undo_timeline.push(UndoEntry::PageEdit);
        }
    }

    pub(crate) fn annotation_text_overlay_layout(
        &self,
        window: Size,
    ) -> Option<(Point, Option<Size>, f32)> {
        let edit = self.tab.annotation.active_text_edit()?;
        let view = self.annotation_page_view(edit.source)?;
        let insets = if self.immersive {
            iced::Padding::ZERO
        } else {
            self.reader_insets_at(window.width)
        };
        if let Some((body_rect, _, m)) =
            crate::annotation::interaction::live_bubble_edit_rect(edit, view)
        {
            return Some((
                Point::new(
                    insets.left + body_rect.x + m.pad_x,
                    insets.top + body_rect.y + m.pad_y,
                ),
                Some(Size::new(
                    (body_rect.width - m.pad_x * 2.0).max(m.font_px * 2.0),
                    (body_rect.height - m.pad_y * 2.0).max(m.row_h),
                )),
                m.font_px,
            ));
        }
        let paper = view.paper_frame();
        let font_px = paper.stroke_px(edit.style.font_size).max(6.0);
        let (local_tl, area_size) = match edit.kind {
            crate::annotation::model::TextKind::Point => {
                (view.paper_norm_to_screen(edit.anchor), None)
            }
            crate::annotation::model::TextKind::Area { end } => {
                let p0 = view.paper_norm_to_screen(edit.anchor);
                let p1 = view.paper_norm_to_screen(end);
                let tl = Point::new(p0.x.min(p1.x), p0.y.min(p1.y));
                let sz = Size::new(
                    (p1.x - p0.x).abs().max(font_px),
                    (p1.y - p0.y)
                        .abs()
                        .max(font_px * edit.style.line_height.max(1.0)),
                );
                (tl, Some(sz))
            }
        };
        Some((
            Point::new(insets.left + local_tl.x, insets.top + local_tl.y),
            area_size,
            font_px,
        ))
    }

    pub(crate) fn annotation_page_view(&self, source: u32) -> Option<PageView> {
        let slot = self.tab.viewer_order.slot_of(source)?;
        let (rect, page_size) = self.tab.viewer.page_geometry(slot)?;
        let rotation = self.tab.edits.current().rotation_of(source);
        let crop = self
            .tab
            .edits
            .current()
            .crop_of(source)
            .unwrap_or(crate::engine::NormalizedCrop::FULL);
        Some(PageView::new(
            rect,
            Size::new(page_size.width, page_size.height),
            rotation,
            crop,
        ))
    }

    fn text_highlight_pages(
        &self,
        start: Point,
        end: Point,
        granularity: crate::engine::Granularity,
    ) -> Vec<(
        u32,
        Vec<(
            crate::annotation::geometry::NormPoint,
            crate::annotation::geometry::NormPoint,
        )>,
    )> {
        self.tab
            .viewer
            .text_highlight_quads(start, end, granularity)
            .into_iter()
            .filter_map(|(slot, page_size, rects)| {
                let (page_rect, _) = self.tab.viewer.page_geometry(slot)?;
                let source = self.tab.viewer_order.source_at(slot);
                let rotation = self.tab.edits.current().rotation_of(source);
                let crop = self
                    .tab
                    .edits
                    .current()
                    .crop_of(source)
                    .unwrap_or(crate::engine::NormalizedCrop::FULL);
                let view = PageView::new(
                    page_rect,
                    Size::new(page_size.width, page_size.height),
                    rotation,
                    crop,
                );
                let w = page_size.width.max(1e-4);
                let h = page_size.height.max(1e-4);
                let quads = rects
                    .into_iter()
                    .map(|r| {
                        let p0 = Point::new(
                            page_rect.x + (r.x0 / w) * page_rect.width,
                            page_rect.y + (r.y0 / h) * page_rect.height,
                        );
                        let p1 = Point::new(
                            page_rect.x + (r.x1 / w) * page_rect.width,
                            page_rect.y + (r.y1 / h) * page_rect.height,
                        );
                        (view.screen_to_paper_norm(p0), view.screen_to_paper_norm(p1))
                    })
                    .collect();
                Some((source, quads))
            })
            .collect()
    }

    fn annotation_page_hit(&self, at: Point) -> Option<PageHit> {
        if let Some((slot, rect, page_size)) = self.tab.viewer.page_at_screen(at) {
            let source = self.tab.viewer_order.source_at(slot);
            let rotation = self.tab.edits.current().rotation_of(source);
            let crop = self
                .tab
                .edits
                .current()
                .crop_of(source)
                .unwrap_or(crate::engine::NormalizedCrop::FULL);
            let view = PageView::new(
                rect,
                Size::new(page_size.width, page_size.height),
                rotation,
                crop,
            );
            return Some(make_page_hit(source, view, at));
        }
        // Allow grabbing handles and the Point/Area Type widget circle slightly outside paper bounds.
        if let Some((source, _)) = self.tab.annotation.selected()
            && let Some(slot) = self.tab.viewer_order.slot_of(source)
            && let Some((rect, page_size)) = self.tab.viewer.page_geometry(slot)
        {
            let needs_wide_pad = self.tab.annotation.selected_annotation().is_some_and(|a| {
                matches!(
                    a.shape,
                    crate::annotation::model::Shape::Text { .. }
                        | crate::annotation::model::Shape::Bubble { .. }
                )
            });
            let pad = if needs_wide_pad {
                crate::annotation::interaction::TYPE_WIDGET_OFFSET_PX + 8.0
            } else {
                crate::annotation::interaction::HANDLE_HIT_PX + 2.0
            };
            let expanded = Rectangle {
                x: rect.x - pad,
                y: rect.y - pad,
                width: rect.width + pad * 2.0,
                height: rect.height + pad * 2.0,
            };
            if expanded.contains(at) {
                let rotation = self.tab.edits.current().rotation_of(source);
                let crop = self
                    .tab
                    .edits
                    .current()
                    .crop_of(source)
                    .unwrap_or(crate::engine::NormalizedCrop::FULL);
                let view = PageView::new(
                    rect,
                    Size::new(page_size.width, page_size.height),
                    rotation,
                    crop,
                );
                return Some(make_page_hit(source, view, at));
            }
        }
        None
    }

    pub(super) fn cancel_sidebar_resize(&mut self) -> bool {
        let Some(origin) = self.gesture.sidebar_resize_origin.take() else {
            return false;
        };
        self.sidebar.width = origin;
        self.sync_reader_viewport();
        true
    }

    fn persist_sidebar_width(&self) {
        if !cfg!(test)
            && let Err(error) = crate::preferences::save_sidebar_width(self.sidebar.width)
        {
            log::warn!("could not save sidebar width: {error}");
        }
    }

    fn next_window_state_revision(&mut self) -> u64 {
        self.window_rt.state_revision = self.window_rt.state_revision.wrapping_add(1);
        self.window_rt.state_revision
    }

    fn shape_or_prepare_window_task(&mut self) -> Task<Message> {
        let border = native_window::window_border_color(self.palette);
        let canvas = native_window::window_canvas_color(self.palette);
        let dark = self.palette.is_dark;
        if !self.window_rt.shown {
            self.window_rt.shown = true;
            native_window::prepare_window_task(
                self.window_rt.id,
                self.window_rt.process_entry,
                border,
                canvas,
                dark,
            )
        } else {
            native_window::shape_window_task(
                self.window_rt.id,
                self.window_rt.process_entry,
                border,
                canvas,
                dark,
            )
        }
    }

    pub(crate) fn clone_drag_slot_for(&self, zone: file_drop::Zone) -> Option<u32> {
        self.clone_drag_slot
            .filter(|(active_zone, _)| *active_zone == zone)
            .map(|(_, slot)| slot)
    }

    pub fn toolbar_hover(&self, control: ToolbarControl) -> f32 {
        self.hover.amount_for(control)
    }

    fn needs_animation_frames(&self, now: Instant) -> bool {
        self.dialog_motion.is_active(now)
            || crate::ui::tactile::needs_frames(now)
            || self.presentation_fade.is_active(now)
            || self.motion.is_active(now)
            || self.tab.viewer.scrolling()
            || self.sidebar.scrolling()
            || self.tab.organizer.scrolling()
            || self.view_transition.is_some()
            || self.hover.is_active(now)
            || self
                .tab_slots
                .iter()
                .any(|slot| slot.width.is_active(now) || slot.slide_x.is_active(now))
            || self
                .tab_drag
                .as_ref()
                .is_some_and(|drag| drag.detach_morph.is_active(now))
            || self.sidebar_animating
            || self.organizer_animating
            || self
                .edit_animation
                .as_ref()
                .is_some_and(|animation| animation.is_active(now))
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::event::listen_with(|event, status, source| match event {
                iced::Event::Keyboard(event)
                    if status == iced::event::Status::Ignored
                        || matches!(event, keyboard::Event::ModifiersChanged(_)) =>
                {
                    window_input(source, Message::Key(event))
                }
                iced::Event::Keyboard(event)
                    if status == iced::event::Status::Captured && page_chord(&event) =>
                {
                    window_input(source, Message::CapturedKey(event))
                }
                _ => None,
            }),
            iced::event::listen_with(escape),
            iced::event::listen_with(window_event),
        ];

        if self.packing_tab.is_none()
            && self.active_tab_id.is_some()
            && let Some(timer) = self.tab.viewer.idle_cache_timer()
        {
            subscriptions.push(timer.map(Message::CompactCache));
        }

        if self.theme_mode == ThemeMode::System {
            subscriptions.push(iced::system::theme_changes().map(Message::SystemThemeChanged));
        }

        if self.presenting() {
            subscriptions.push(iced::event::listen_with(|event, _, source| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { .. }) => {
                    window_input(source, Message::PresentationMouseMoved)
                }
                _ => None,
            }));
        }

        if self.tab_drag.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, source| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => window_input(
                    source,
                    Message::Tabs(crate::ui::tabs::Message::DragMove(position)),
                ),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => window_input(source, Message::Tabs(crate::ui::tabs::Message::DragRelease)),
                _ => None,
            }));
        }

        if self.toast.is_some()
            || self.jobs.pending_print.is_some()
            || self.probe.screenshot_countdown.is_some()
            || self.probe.resting_since.is_some()
            || self.presentation_cursor_visible()
            || self.window_rt.prefs_save_at.is_some()
        {
            let interval = if self.presentation_cursor_visible() {
                100
            } else {
                200
            };
            subscriptions
                .push(iced::time::every(Duration::from_millis(interval)).map(Message::Tick));
        }

        if self.external_drop.hovering {
            subscriptions
                .push(iced::time::every(Duration::from_millis(16)).map(|_| Message::ExternalPoll));
            #[cfg(not(windows))]
            subscriptions.push(iced::event::listen_with(|event, _, source| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    window_input(source, Message::ExternalPosition(Some(position)))
                }
                _ => None,
            }));
        }
        let frame_events =
            || iced::advanced::subscription::from_recipe(FrameEvents(self.window_rt.id));
        if self.needs_animation_frames(Instant::now()) {
            subscriptions.push(frame_events().map(Message::Animate));
        }

        if self.probe.scroll_test.is_some() {
            subscriptions.push(frame_events().map(Message::Frame));
        }

        Subscription::batch(subscriptions)
    }

    pub(super) fn flush_window_preferences(&mut self) {
        if self.window_rt.prefs_save_at.take().is_some() && !cfg!(test) {
            let _ = crate::preferences::save_window_preferences(self.window_rt.saved);
        }
    }

    pub(crate) fn has_pending_engine_events(&self) -> bool {
        self.tab.pending.load(Ordering::Acquire)
            || self.print_pending.load(Ordering::Acquire)
            || page_clipboard::notice_pending()
    }

    pub fn view(&self) -> Element<'_, Message> {
        trace::mark("first view");
        ui::view(self)
    }
}

fn resolve_palette(
    mode: ThemeMode,
    system_light: Option<bool>,
    chrome: theme::ChromeStyle,
    accent: AccentStyle,
) -> Palette {
    let light = match mode {
        ThemeMode::Light => true,
        ThemeMode::Dark => false,
        ThemeMode::System => system_light.unwrap_or(false),
    };
    let palette = if light { Palette::LIGHT } else { Palette::DARK };
    palette.with_chrome(chrome).with_accent(accent)
}

pub(crate) fn step_match(modifiers: &keyboard::Modifiers) -> i8 {
    if modifiers.shift() { -1 } else { 1 }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024 * 1024) as f64)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn rotation(state: &EditState, source: u32) -> u8 {
    state
        .rotations()
        .find_map(|(page, turns)| (page == source).then_some(turns))
        .unwrap_or(0)
}

fn edit_changes(previous: &EditState, next: &EditState) -> (EditKind, Vec<(u32, Option<u32>, i8)>) {
    let deleted: Vec<_> = previous
        .order
        .as_sources()
        .iter()
        .copied()
        .filter(|source| next.order.slot_of(*source).is_none())
        .map(|source| (previous.order.slot_of(source).unwrap_or(0), None, 0))
        .collect();
    if !deleted.is_empty() {
        return (EditKind::Delete, deleted);
    }

    let rotated: Vec<_> = previous
        .order
        .as_sources()
        .iter()
        .copied()
        .filter_map(|source| {
            let old = rotation(previous, source);
            let new = rotation(next, source);
            let delta = (new + 4 - old) % 4;
            let turns = match delta {
                1 => 1,
                2 => 2,
                3 => -1,
                _ => return None,
            };
            Some((
                previous.order.slot_of(source)?,
                next.order.slot_of(source),
                turns,
            ))
        })
        .collect();
    (EditKind::Rotate, rotated)
}

/// Shows a newly loaded document: from the top, or the first time, the way
/// the command line asked.
fn present(
    viewer: &mut Viewer,
    sidebar: &mut sidebar::State,
    options: &mut Options,
    doc: Arc<DocInfo>,
    defaults: ReadingDefaults,
) {
    sidebar.set_document(&doc);
    sidebar.show(sidebar::Tab::Pages);
    let image = crate::formats::is_image(&doc.path);
    if !image {
        match defaults.layout {
            Some(DefaultLayout::Single) => viewer.set_double_page(false),
            Some(DefaultLayout::Double) => viewer.set_double_page(true),
            _ => {}
        }
    }
    viewer.set_document(doc);
    if image {
        viewer.set_double_page(false);
        viewer.set_fit(Fit::Page);
        sidebar.open = false;
    }

    match options.sidebar.take().as_deref() {
        Some("pages") => sidebar.show(sidebar::Tab::Pages),
        Some("outline") => sidebar.show(sidebar::Tab::Outline),
        _ => {}
    }

    if options.select_all {
        viewer.select_all();
    }

    if !image && options.zoom.is_none() {
        match defaults.zoom {
            Some(DefaultZoom::FitWidth) => viewer.set_fit(Fit::Width),
            Some(DefaultZoom::FitPage) => viewer.set_fit(Fit::Page),
            Some(DefaultZoom::Manual(zoom)) => {
                viewer.zoom_to(zoom, None);
                viewer.go_to_page(0);
            }
            None => {}
        }
    }

    if let Some(zoom) = options.zoom.take() {
        viewer.zoom_to(zoom, None);
    }

    if let Some(page) = options.page.take() {
        viewer.go_to_page(page.saturating_sub(1));
    }
}

/// Pages whose thumbnails the sidebar is showing.
fn sidebar_thumbnails(
    sidebar: &sidebar::State,
    order: &PageOrder,
    document_order: &PageOrder,
) -> Vec<u32> {
    if sidebar.open && sidebar.tab == sidebar::Tab::Pages {
        sidebar
            .visible_page_slots(order, document_order)
            .filter_map(|slot| document_order.slot_of(order.source_at(slot as u32)))
            .collect()
    } else {
        Vec::new()
    }
}

fn reader_wanted(viewer: &mut Viewer, sidebar_pages: &[u32]) -> engine::Wanted {
    let mut wanted = viewer.wanted(0..0);
    let thumbnails = viewer.wanted_thumbnails(sidebar_pages);

    for page in thumbnails.thumbnails {
        if !wanted.thumbnails.contains(&page) {
            wanted.thumbnails.push(page);
        }
    }

    wanted
}

/// Escape, whether or not a widget took it: a focused text field does, to
/// drop its focus, and the key should still close the find bar.
fn escape(event: iced::Event, _status: iced::event::Status, source: window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::Escape),
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Tab),
            modifiers,
            repeat: false,
            ..
        }) if modifiers.is_empty() => Some(Message::ToggleImmersive),
        _ => None,
    }
    .and_then(|message| window_input(source, message))
}

fn page_chord(event: &keyboard::Event) -> bool {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
        return false;
    };
    if !modifiers.command() || modifiers.shift() || modifiers.alt() {
        return false;
    }
    matches!(
        key.as_ref(),
        Key::Character(ch) if ch.eq_ignore_ascii_case("c") || ch.eq_ignore_ascii_case("v")
    )
}

// A redraw in another window must not advance this window's animations.
struct FrameEvents(window::Id);

impl iced::advanced::subscription::Recipe for FrameEvents {
    type Output = Instant;

    fn hash(&self, state: &mut iced::advanced::subscription::Hasher) {
        use std::hash::Hash;

        std::any::TypeId::of::<Self>().hash(state);
        self.0.hash(state);
    }

    fn stream(
        self: Box<Self>,
        input: iced::advanced::subscription::EventStream,
    ) -> iced::futures::stream::BoxStream<'static, Instant> {
        use iced::advanced::subscription::Event;

        Box::pin(input.filter_map(move |event| {
            std::future::ready(match event {
                Event::Interaction {
                    window: id,
                    event: iced::Event::Window(window::Event::RedrawRequested(now)),
                    ..
                } if id == self.0 => Some(now),
                _ => None,
            })
        }))
    }
}

fn window_input(source: window::Id, message: Message) -> Option<Message> {
    Some(Message::WindowInput {
        source,
        message: Box::new(message),
    })
}

fn maximized_state_task(id: window::Id, revision: u64) -> Task<Message> {
    window::is_minimized(id).then(move |minimized| {
        let minimized = minimized == Some(true);
        window::is_maximized(id).map(move |maximized| Message::WindowMaximized {
            revision,
            maximized,
            minimized,
        })
    })
}

/// The window events the app acts on. The rest are left out on purpose:
/// every message rebuilds the view and redraws, and Windows reports a move
/// for each step of dragging the window, which made the drag stutter.
fn window_event(
    event: iced::Event,
    status: iced::event::Status,
    source: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Window(window::Event::CloseRequested) => {
            Some(Message::WindowAction(WindowAction::Close))
        }
        iced::Event::Window(window::Event::Focused) => Some(Message::WindowFocus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Message::WindowFocus(false)),
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
        iced::Event::Window(window::Event::FileHovered(path)) => Some(Message::FileHovered(path)),
        iced::Event::Window(window::Event::FilesHoveredLeft) => Some(Message::FileHoverLeft),
        iced::Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::WindowSize(size))
        }
        iced::Event::Window(window::Event::Rescaled(scale_factor)) => {
            Some(Message::ScaleFactor(scale_factor))
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Back))
            if status == iced::event::Status::Ignored =>
        {
            Some(Message::NavigateBack)
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Forward))
            if status == iced::event::Status::Ignored =>
        {
            Some(Message::NavigateForward)
        }
        _ => None,
    }
    .and_then(|message| window_input(source, message))
}

pub(super) fn cursor_if_over_window_task(id: window::Id) -> Task<Option<Point>> {
    window::run(id, |window| {
        if native_window::cursor_over_window(window) {
            native_drop_position(window)
        } else {
            None
        }
    })
}

fn external_position_task(id: window::Id) -> Task<Message> {
    window::run(id, native_drop_position).map(Message::ExternalPosition)
}

fn native_drop_position(window: &dyn window::Window) -> Option<Point> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::Graphics::Gdi::ScreenToClient;
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let handle = native_window::window_handle(window);
        if handle == 0 {
            return None;
        }
        let hwnd = HWND(handle as *mut _);
        let mut point = POINT::default();
        // The window handle is borrowed from Iced; convert physical screen pixels to logical client coordinates.
        unsafe {
            GetCursorPos(&mut point).ok()?;
            if !ScreenToClient(hwnd, &mut point).as_bool() {
                return None;
            }
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            Some(Point::new(point.x as f32 / scale, point.y as f32 / scale))
        }
    }
    #[cfg(target_os = "macos")]
    {
        native_window::macos_cursor_position(window)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = window;
        None
    }
}

/// The default executor starts a thread per core. All that runs on it here
/// is a timer and the wait for a dialog to close, so one thread will do.
struct Executor(tokio::runtime::Runtime);

impl iced::Executor for Executor {
    fn new() -> Result<Self, std::io::Error> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map(Self)
    }

    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        drop(self.0.spawn(future));
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.0.block_on(future)
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.0.enter();
        f()
    }
}

fn window_icon() -> Option<window::Icon> {
    let icon = image::load_from_memory_with_format(
        include_bytes!("../../assets/icon/folio.png"),
        image::ImageFormat::Png,
    )
    .ok()?
    .into_rgba8();

    let (width, height) = icon.dimensions();

    window::icon::from_rgba(icon.into_raw(), width, height).ok()
}

pub fn run(options: Options) -> iced::Result {
    window_host::run(options)
}
