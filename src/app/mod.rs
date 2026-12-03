//! Application state and the message loop.

mod document;
mod events;
mod file_dialog;
pub(crate) mod macos_menu;
pub(crate) mod native_window;
mod navigation;
mod presentation;
mod shortcuts;
pub(crate) mod tabs;
#[cfg(test)]
mod tests;
mod types;
mod update;

pub(crate) use types::{EditAnimation, EditKind, Opening, PageEditAnimation};
pub use types::{
    Find, LeaveChoice, Message, Once, Options, Toast, Tone, ToolbarControl, ViewMode, WindowAction,
};
use types::{LeaveAction, PendingEdit, PendingJob, UndoEntry};

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, Key, key::Named};
use iced::window;
use iced::{Element, Point, Rectangle, Size, Subscription, Task};

use crate::annotation::geometry::PageTransform;
use crate::annotation::interaction::{PageHit, PointerMods};
use crate::annotation::state::make_page_hit;
use crate::annotation::{AnnotationMessage, AnnotationState, tool::ToolId};
use crate::engine::{self, DocInfo, Engine, JobKind, Target, print};
use crate::i18n::Language;
use crate::motion::{Motion, Tween};
use crate::preferences::{AccentStyle, FontRendering, HiddenPreferences, ThemeMode, WheelBehavior};
use crate::trace;
use crate::ui::order::{EditHistory, EditState, PageOrder};
use crate::ui::theme::{self, Palette};
use crate::ui::viewer::{Fit, Interaction, Viewer};
use crate::ui::{self, dialog, file_drop, icon, organizer, sidebar};
use crate::web;

pub struct App {
    engine: Engine,
    events: std::sync::mpsc::Receiver<engine::Event>,
    /// Shared channel used by every tab's [`Engine`] to wake the Iced loop.
    waker: mpsc::UnboundedSender<()>,
    /// Set by the engine when it adds to `events`; while it is set, a
    /// [`Message::Engine`] is on its way.
    pending: Arc<AtomicBool>,
    pub viewer: Viewer,
    pub view_mode: ViewMode,
    pub(crate) window_size: Size,
    pub(crate) view_transition: Option<ui::transition::Transition>,
    pub order: PageOrder,
    pub edits: EditHistory,
    /// Physical source order currently loaded in the viewer.
    pub(crate) viewer_order: PageOrder,
    pub(super) navigation: navigation::History,
    pub organizer: organizer::State,
    pub sidebar: sidebar::State,
    pub annotation: AnnotationState,
    pub crop: Option<ui::crop::CropSession>,
    undo_timeline: Vec<UndoEntry>,
    redo_timeline: Vec<UndoEntry>,
    annotation_consumed_press: bool,
    annotation_space_held: bool,
    trackpad_rotate_accum: f32,
    pending_rotate_start_angle: Option<f32>,
    sidebar_resize_origin: Option<Option<f32>>,
    reader_sidebar_open: bool,
    pdf_layout_before_image: Option<(bool, bool)>,
    pub palette: Palette,
    pub(crate) chrome_style: theme::ChromeStyle,
    pub hidden: HiddenPreferences,
    pub theme_mode: ThemeMode,
    system_theme_light: Option<bool>,
    pub language: Language,
    pub motion: Motion,
    pub immersive: bool,
    presentation: Option<presentation::Session>,
    pub toolbar_hover_control: Option<ToolbarControl>,
    pub toolbar_hover_amount: Tween,
    pub window_maximized: bool,
    pub(crate) always_on_top: bool,
    window_state_revision: u64,
    saved_window: crate::preferences::WindowPreferences,
    pending_initial_maximize_until: Option<Instant>,
    window_prefs_save_at: Option<Instant>,
    window_shown: bool,
    last_menu_state: Option<macos_menu::MenuState>,
    pub page_input: String,
    pub find: Find,
    pub toast: Option<Toast>,
    pub opening: Option<Opening>,
    pub more_open: bool,
    pub recent_menu_open: bool,
    pub can_merge_windows: bool,
    pub recent_files: Vec<PathBuf>,
    pub remember_reading: bool,
    pub open_in_tabs: bool,
    window_focused: bool,
    bring_to_front_on_ready: bool,
    reading_store: crate::reading::Store,
    reading_path: Option<PathBuf>,
    reading_suppressed: bool,
    export_prefs: Option<crate::preferences::ExportPreferences>,
    pub external_drop: file_drop::State,
    pub(crate) clone_drag_slot: Option<(file_drop::Zone, u32)>,
    pub dialog: Option<dialog::State>,
    pub dialog_motion: Tween,
    pub presentation_fade: Tween,
    dialog_serial: u64,
    estimate_revision: u64,
    leave_action: Option<LeaveAction>,
    leave_after_save: bool,
    pending_edit: Option<PendingEdit>,
    pending_job: Option<PendingJob>,
    pending_print: Option<(u64, u64)>,
    pub(crate) edit_animation: Option<EditAnimation>,
    sidebar_animating: bool,
    organizer_animating: bool,
    last_wanted: Option<(u64, engine::Wanted)>,
    modifiers: keyboard::Modifiers,
    options: Options,
    /// Frames to wait before taking the requested screenshot.
    screenshot_countdown: Option<u8>,
    scroll_test: Option<ScrollTest>,
    /// Open document tabs (active slot has `session == None`; dormant slots hold
    /// their isolated [`tabs::TabSession`]). Hidden by UI when `<= 1`.
    pub(crate) tab_slots: Vec<tabs::TabSlot>,
    /// Index of the currently active tab in [`Self::tab_slots`].
    pub(crate) active_tab: usize,
    /// Monotonic counter used to keep the most recently used dormant tabs warm
    /// while trimming decoded tile caches on older dormant tabs.
    pub(crate) tab_activation_seq: u64,
    /// Index of the tab currently under the pointer (drives the left `×` button & divider hiding).
    pub(crate) hovered_tab: Option<usize>,
    /// Active drag-to-tear-off gesture on the tab bar.
    pub(crate) tab_drag: Option<tabs::TabDrag>,
    /// Timestamp of the most recent external file drop, used to group simultaneous
    /// multi-file OS drops so only the first activates while the rest load in background tabs.
    recent_drop_batch_at: Option<Instant>,
    /// When the scroll test finished scrolling.
    resting_since: Option<Instant>,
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

impl App {
    pub fn boot(options: Options) -> (Self, Task<Message>) {
        // Events are queued here and taken in a batch; the stream only
        // carries the news that there are some. A burst of tiles is then one
        // update of the interface rather than one each.
        let (sender, events) = std::sync::mpsc::channel();
        let (waker, woken) = mpsc::unbounded();
        let pending = Arc::new(AtomicBool::new(false));

        let engine = Engine::spawn({
            let pending = pending.clone();
            let waker = waker.clone();

            move |event| {
                let _ = sender.send(event);

                if !pending.swap(true, Ordering::SeqCst) {
                    let _ = waker.unbounded_send(());
                }
            }
        });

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
        engine.set_lcd_text(hidden.font_rendering == FontRendering::Sharp);
        let chrome_style = options
            .chrome
            .or(hidden.chrome)
            .unwrap_or_else(theme::ChromeStyle::platform_default);
        let palette = resolve_palette(theme_mode, system_theme_light, chrome_style, hidden.accent);
        let mut viewer = Viewer::default();
        viewer.set_wheel_zoom_default(hidden.wheel_behavior == WheelBehavior::Zoom);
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
            engine,
            events,
            waker,
            pending,
            viewer,
            view_mode: ViewMode::Reader,
            window_size: initial_window_size,
            view_transition: None,
            order: PageOrder::default(),
            edits: EditHistory::default(),
            viewer_order: PageOrder::default(),
            navigation: navigation::History::default(),
            organizer: organizer::State::default(),
            sidebar: sidebar::State::default(),
            annotation: AnnotationState::default(),
            crop: None,
            undo_timeline: Vec::new(),
            redo_timeline: Vec::new(),
            annotation_consumed_press: false,
            annotation_space_held: false,
            trackpad_rotate_accum: 0.0,
            pending_rotate_start_angle: None,
            sidebar_resize_origin: None,
            reader_sidebar_open: true,
            pdf_layout_before_image: None,
            palette,
            chrome_style,
            hidden,
            theme_mode,
            system_theme_light,
            language,
            motion: Motion::default(),
            immersive: false,
            presentation: None,
            toolbar_hover_control: None,
            toolbar_hover_amount: Tween::new(0.0),
            window_maximized: false,
            always_on_top: false,
            window_state_revision: 0,
            saved_window,
            pending_initial_maximize_until,
            window_prefs_save_at: None,
            window_shown: !cfg!(windows) || cfg!(test),
            last_menu_state: None,
            page_input: String::new(),
            find: Find::default(),
            toast: None,
            opening: None,
            more_open: false,
            recent_menu_open: false,
            can_merge_windows: false,
            recent_files: if cfg!(test) {
                Vec::new()
            } else {
                crate::preferences::load_recent_files()
            },
            remember_reading: !cfg!(test) && crate::preferences::load_remember(),
            open_in_tabs: cfg!(test) || crate::preferences::load_open_in_tabs(),
            window_focused: true,
            bring_to_front_on_ready: options.new_window,
            reading_store: crate::reading::Store::default(),
            reading_path: if cfg!(test) {
                None
            } else {
                crate::preferences::directory().map(|p| p.join("reading.json"))
            },
            reading_suppressed: false,
            export_prefs: None,
            external_drop: file_drop::State::default(),
            clone_drag_slot: None,
            dialog: None,
            dialog_motion: Tween::new(0.0),
            presentation_fade: Tween::new(0.0),
            dialog_serial: 0,
            estimate_revision: 0,
            leave_action: None,
            leave_after_save: false,
            pending_edit: None,
            pending_job: None,
            pending_print: None,
            edit_animation: None,
            sidebar_animating: false,
            organizer_animating: false,
            last_wanted: None,
            modifiers: keyboard::Modifiers::default(),
            options,
            screenshot_countdown: None,
            scroll_test: None,
            tab_slots: demo_tabs,
            active_tab: 0,
            tab_activation_seq: 0,
            hovered_tab: None,
            tab_drag: None,
            recent_drop_batch_at: None,
            resting_since: None,
        };

        if !cfg!(test) {
            crate::instance::register_current_window();
        }

        trace::mark("boot");

        // The window does not exist yet, but where the page view will be in
        // it is known. Assuming that much lets the engine render the first
        // screen while the graphics device is still starting; if the guess
        // is off, the view corrects it when it is first laid out.
        if let Some(scale_factor) = app.options.scale_factor {
            app.viewer.set_scale_factor(scale_factor);
            icon::set_scale_factor(scale_factor);
        }

        app.sidebar.open = !matches!(app.options.sidebar.as_deref(), Some("hidden"));
        if !cfg!(test) && app.options.screenshot.is_none() && app.options.scroll_test.is_none() {
            app.sidebar.width = crate::preferences::load_sidebar_width();
        }
        app.reader_sidebar_open = app.sidebar.open;
        app.motion.sidebar = crate::motion::Spring::new(if app.sidebar.open { 1.0 } else { 0.0 });

        let window_size = app.options.window_size.unwrap_or(WINDOW);
        let top_layout = app.top_chrome_layout_at(window_size.width);
        let view = app.page_view_size_at(window_size);

        // Frosted top-bar backdrop is kept off for now; it can be wired to a
        // dedicated Settings toggle later.
        app.viewer.set_frosted_backdrop(false);
        app.viewer.set_viewport(view);
        app.sidebar.height = (window_size.height
            - top_layout.sidebar_top
            - theme::sidebar_bottom_for(app.chrome_style)
            - sidebar::header_height(app.chrome_style)
            - sidebar::footer_height())
        .max(0.0);
        app.view_mode = if app.options.organizer {
            ViewMode::Organizer
        } else {
            ViewMode::Reader
        };
        if app.view_mode == ViewMode::Organizer {
            app.sidebar.open = false;
            app.motion.sidebar = crate::motion::Spring::new(0.0);
        }

        if let Some(path) = app.options.file.clone() {
            app.open(path);
        } else if app.options.screenshot.is_some() {
            app.screenshot_countdown = Some(3);
        }

        let events = Task::stream(woken.map(|()| Message::Engine));
        let (activate_tx, activate_rx) = mpsc::unbounded();
        if !cfg!(test) {
            crate::instance::install_activation_sink(Box::new(move |command| {
                let _ = activate_tx.unbounded_send(command);
            }));
        }
        let activations = Task::stream(activate_rx.map(Message::ExternalActivate));
        let menu_events = if cfg!(target_os = "macos") && !cfg!(test) {
            let (menu_tx, menu_rx) = mpsc::unbounded();
            macos_menu::install_sink(Box::new(move |command| {
                let _ = menu_tx.unbounded_send(command);
            }));
            Task::stream(menu_rx.map(Message::MenuCommand))
        } else {
            Task::none()
        };
        let open_file_events = if cfg!(target_os = "macos") && !cfg!(test) {
            let (open_tx, open_rx) = mpsc::unbounded();
            macos_menu::install_open_file_handler(Box::new(move |path| {
                let _ = open_tx.unbounded_send(path);
            }));
            Task::stream(open_rx.map(Message::OpenExternal))
        } else {
            Task::none()
        };
        let trackpad_events = if cfg!(target_os = "macos") && !cfg!(test) {
            let (trackpad_tx, trackpad_rx) = mpsc::unbounded();
            native_window::install_trackpad_sink(Box::new(move |gesture| {
                let _ = trackpad_tx.unbounded_send(gesture);
            }));
            Task::stream(trackpad_rx.map(Message::TrackpadGesture))
        } else {
            Task::none()
        };
        let scale = window::oldest()
            .and_then(window::scale_factor)
            .map(Message::ScaleFactor);
        let maximized = maximized_state_task(app.window_state_revision);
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
        if !cfg!(test) && !app.options.demo_tabs {
            for path in crate::instance::take_pending_open_requests() {
                app.open_in_background_tab(path);
            }
        }
        let restore_maximized = if app.pending_initial_maximize_until.is_some() {
            native_window::maximize_on_boot_task()
        } else {
            Task::none()
        };
        let bring_to_front = if app.options.new_window {
            native_window::activate_foreground_task()
        } else {
            Task::none()
        };

        (
            app,
            Task::batch([
                events,
                activations,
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
        match self.viewer.document() {
            Some(doc) if !doc.title.is_empty() => format!(
                "{}{} — Folio Flow",
                if self.is_dirty() { "● " } else { "" },
                doc.title
            ),
            _ => "Folio Flow".into(),
        }
    }

    pub fn theme(&self) -> iced::Theme {
        self.palette.iced(self.language)
    }

    pub fn presenting(&self) -> bool {
        self.presentation.is_some()
    }

    pub(crate) fn sidebar_resizing(&self) -> bool {
        self.sidebar_resize_origin.is_some()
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
        if !self.immersive && !self.presenting() && self.view_mode == ViewMode::Reader {
            let view = self.page_view_size_at(self.window_size);
            self.viewer.set_viewport(view);
        }
    }

    pub fn can_undo(&self) -> bool {
        self.edits.can_undo() || self.annotation.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.edits.can_redo() || self.annotation.can_redo()
    }

    fn record_annotation_undo(&mut self) {
        self.undo_timeline.push(UndoEntry::Annotation);
        self.redo_timeline.clear();
        self.edits.clear_redo();
    }

    fn record_page_edit_undo(&mut self) {
        self.undo_timeline.push(UndoEntry::PageEdit);
        self.redo_timeline.clear();
        self.annotation.clear_redo();
    }

    fn perform_undo(&mut self) {
        while let Some(entry) = self.undo_timeline.pop() {
            match entry {
                UndoEntry::Annotation if self.annotation.can_undo() => {
                    if self.annotation.undo() {
                        self.redo_timeline.push(UndoEntry::Annotation);
                    }
                    return;
                }
                UndoEntry::PageEdit if self.edits.can_undo() => {
                    if self.undo_edit() {
                        self.redo_timeline.push(UndoEntry::PageEdit);
                    } else {
                        self.undo_timeline.push(UndoEntry::PageEdit);
                    }
                    return;
                }
                _ => continue,
            }
        }
        if self.annotation.can_undo() {
            if self.annotation.undo() {
                self.redo_timeline.push(UndoEntry::Annotation);
            }
        } else if self.edits.can_undo() && self.undo_edit() {
            self.redo_timeline.push(UndoEntry::PageEdit);
        }
    }

    fn perform_redo(&mut self) {
        while let Some(entry) = self.redo_timeline.pop() {
            match entry {
                UndoEntry::Annotation if self.annotation.can_redo() => {
                    if self.annotation.redo() {
                        self.undo_timeline.push(UndoEntry::Annotation);
                    }
                    return;
                }
                UndoEntry::PageEdit if self.edits.can_redo() => {
                    if self.redo_edit() {
                        self.undo_timeline.push(UndoEntry::PageEdit);
                    } else {
                        self.redo_timeline.push(UndoEntry::PageEdit);
                    }
                    return;
                }
                _ => continue,
            }
        }
        if self.annotation.can_redo() {
            if self.annotation.redo() {
                self.undo_timeline.push(UndoEntry::Annotation);
            }
        } else if self.edits.can_redo() && self.redo_edit() {
            self.undo_timeline.push(UndoEntry::PageEdit);
        }
    }

    pub(crate) fn annotation_text_overlay_layout(
        &self,
        window: Size,
    ) -> Option<(Point, Option<Size>, f32)> {
        let edit = self.annotation.active_text_edit()?;
        let slot = self.viewer_order.slot_of(edit.source)?;
        let (page_rect, page_size) = self.viewer.page_geometry(slot)?;
        let tf = PageTransform::new(page_rect, self.edits.current().rotation_of(edit.source));
        let insets = if self.immersive {
            iced::Padding::ZERO
        } else {
            self.reader_insets_at(window.width)
        };
        let page_pts = Size::new(page_size.width, page_size.height);
        if let Some((body_rect, _, m)) =
            crate::annotation::interaction::live_bubble_edit_rect(edit, tf, page_pts)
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
        let font_px = tf.stroke_px(edit.style.font_size, page_pts).max(6.0);
        let (local_tl, area_size) = match edit.kind {
            crate::annotation::model::TextKind::Point => (tf.norm_to_screen(edit.anchor), None),
            crate::annotation::model::TextKind::Area { end } => {
                let p0 = tf.norm_to_screen(edit.anchor);
                let p1 = tf.norm_to_screen(end);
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

    fn annotation_page_transform(&self, source: u32) -> Option<PageTransform> {
        let slot = self.viewer_order.slot_of(source)?;
        let (rect, _) = self.viewer.page_geometry(slot)?;
        let rotation = self.edits.current().rotation_of(source);
        Some(PageTransform::new(rect, rotation))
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
        use crate::annotation::geometry::VisPoint;
        self.viewer
            .text_highlight_quads(start, end, granularity)
            .into_iter()
            .filter_map(|(slot, page_size, rects)| {
                let (page_rect, _) = self.viewer.page_geometry(slot)?;
                let source = self.viewer_order.source_at(slot);
                let rotation = self.edits.current().rotation_of(source);
                let tf = PageTransform::new(page_rect, rotation);
                let aspect = tf.aspect();
                let w = page_size.width.max(1e-4);
                let h = page_size.height.max(1e-4);
                let quads = rects
                    .into_iter()
                    .map(|r| {
                        let a = tf.vis_to_norm(VisPoint::new((r.x0 / w) * aspect, r.y0 / h));
                        let b = tf.vis_to_norm(VisPoint::new((r.x1 / w) * aspect, r.y1 / h));
                        (a, b)
                    })
                    .collect();
                Some((source, quads))
            })
            .collect()
    }

    fn annotation_page_hit(&self, at: Point) -> Option<PageHit> {
        if let Some((slot, rect, page_size)) = self.viewer.page_at_screen(at) {
            let source = self.viewer_order.source_at(slot);
            let rotation = self.edits.current().rotation_of(source);
            return Some(make_page_hit(
                source,
                rect,
                rotation,
                Size::new(page_size.width, page_size.height),
                at,
            ));
        }
        // Allow grabbing handles and the Point/Area Type widget circle slightly outside paper bounds.
        if let Some((source, _)) = self.annotation.selected()
            && let Some(slot) = self.viewer_order.slot_of(source)
            && let Some((rect, page_size)) = self.viewer.page_geometry(slot)
        {
            let needs_wide_pad = self.annotation.selected_annotation().is_some_and(|a| {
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
                let rotation = self.edits.current().rotation_of(source);
                return Some(make_page_hit(
                    source,
                    rect,
                    rotation,
                    Size::new(page_size.width, page_size.height),
                    at,
                ));
            }
        }
        None
    }

    pub(super) fn cancel_sidebar_resize(&mut self) -> bool {
        let Some(origin) = self.sidebar_resize_origin.take() else {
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
        self.window_state_revision = self.window_state_revision.wrapping_add(1);
        self.window_state_revision
    }

    fn shape_or_prepare_window_task(&mut self) -> Task<Message> {
        let border = native_window::window_border_color(self.palette);
        let canvas = native_window::window_canvas_color(self.palette);
        let dark = self.palette.is_dark;
        if !self.window_shown {
            self.window_shown = true;
            native_window::prepare_window_task(border, canvas, dark)
        } else {
            native_window::shape_window_task(border, canvas, dark)
        }
    }

    pub(crate) fn clone_drag_slot_for(&self, zone: file_drop::Zone) -> Option<u32> {
        self.clone_drag_slot
            .filter(|(active_zone, _)| *active_zone == zone)
            .map(|(_, slot)| slot)
    }

    pub fn toolbar_hover(&self, control: ToolbarControl) -> f32 {
        if self.toolbar_hover_control == Some(control) {
            self.toolbar_hover_amount.value
        } else {
            0.0
        }
    }

    fn needs_animation_frames(&self, now: Instant) -> bool {
        self.dialog_motion.is_active(now)
            || crate::ui::tactile::needs_frames(now)
            || self.presentation_fade.is_active(now)
            || self.motion.is_active(now)
            || self.viewer.scrolling()
            || self.sidebar.scrolling()
            || self.organizer.scrolling()
            || self.view_transition.is_some()
            || self.toolbar_hover_amount.is_active(now)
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
            keyboard::listen().map(Message::Key),
            iced::event::listen_with(escape),
            iced::event::listen_with(window_event),
        ];

        if self.theme_mode == ThemeMode::System {
            subscriptions.push(iced::system::theme_changes().map(Message::SystemThemeChanged));
        }

        if self.presenting() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { .. }) => {
                    Some(Message::PresentationMouseMoved)
                }
                _ => None,
            }));
        }

        if self.tab_drag.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::TabDragMove(position))
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => Some(Message::TabDragRelease),
                _ => None,
            }));
        }

        if self.toast.is_some()
            || self.screenshot_countdown.is_some()
            || self.resting_since.is_some()
            || self.presentation_cursor_visible()
        {
            let interval = if self.presentation_cursor_visible() {
                100
            } else {
                200
            };
            subscriptions
                .push(iced::time::every(Duration::from_millis(interval)).map(Message::Tick));
        } else if !cfg!(test)
            && self.options.screenshot.is_none()
            && self.options.scroll_test.is_none()
        {
            subscriptions.push(iced::time::every(Duration::from_millis(300)).map(Message::Tick));
        }

        if self.external_drop.hovering {
            subscriptions
                .push(iced::time::every(Duration::from_millis(16)).map(|_| Message::ExternalPoll));
            #[cfg(not(windows))]
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::ExternalPosition(Some(position)))
                }
                _ => None,
            }));
        }
        if self.needs_animation_frames(Instant::now()) {
            subscriptions.push(window::frames().map(Message::Animate));
        }

        if self.scroll_test.is_some() {
            subscriptions.push(window::frames().map(Message::Frame));
        }

        Subscription::batch(subscriptions)
    }

    pub(super) fn flush_window_preferences(&mut self) {
        if self.window_prefs_save_at.take().is_some() && !cfg!(test) {
            let _ = crate::preferences::save_window_preferences(self.saved_window);
        }
    }

    pub(crate) fn has_pending_engine_events(&self) -> bool {
        self.pending.load(Ordering::Acquire)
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

fn step_match(modifiers: &keyboard::Modifiers) -> i8 {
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
) {
    sidebar.set_document(&doc);
    sidebar.show(sidebar::Tab::Pages);
    let image = crate::formats::is_image(&doc.path);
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
fn escape(
    event: iced::Event,
    _status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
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
}

fn maximized_state_task(revision: u64) -> Task<Message> {
    window::oldest()
        .and_then(window::is_maximized)
        .map(move |maximized| Message::WindowMaximized {
            revision,
            maximized,
        })
}

/// The window events the app acts on. The rest are left out on purpose:
/// every message rebuilds the view and redraws, and Windows reports a move
/// for each step of dragging the window, which made the drag stutter.
fn window_event(
    event: iced::Event,
    status: iced::event::Status,
    _window: window::Id,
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
}

fn external_position_task(drop: Option<PathBuf>) -> Task<Message> {
    window::oldest().and_then(move |id| {
        let drop = drop.clone();
        window::run(id, native_drop_position).map(move |point| {
            if let Some(path) = &drop {
                Message::DropAt {
                    path: path.clone(),
                    point,
                }
            } else {
                Message::ExternalPosition(point)
            }
        })
    })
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
    let saved = crate::preferences::load_window_preferences();
    let size = options
        .window_size
        .unwrap_or_else(|| Size::new(saved.width, saved.height));

    iced::application(move || App::boot(options.clone()), App::update, App::view)
        .executor::<Executor>()
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .settings(iced::Settings {
            id: Some("Folio Flow".into()),
            default_text_size: ui::theme::TEXT.into(),
            default_font: ui::font(),
            ..iced::Settings::default()
        })
        .window(window::Settings {
            size,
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
        })
        .run()
}
