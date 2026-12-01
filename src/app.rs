//! Application state and the message loop.

mod file_dialog;
pub(crate) mod macos_menu;
pub(crate) mod native_window;
mod navigation;
mod presentation;
mod shortcuts;
pub(crate) mod tabs;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::advanced::image as iced_image;
use iced::futures::StreamExt;
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::canvas;
use iced::widget::scrollable;
use iced::window;
use iced::{Element, Point, Rectangle, Size, Subscription, Task, Vector};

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
use crate::ui::viewer::{Fit, Interaction, PageSnapshot, Viewer};
use crate::ui::{self, dialog, file_drop, icon, organizer, sidebar};
use crate::web;

/// Options taken from the command line.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub file: Option<PathBuf>,
    /// Additional files passed on the command line, opened as extra tabs after `file`.
    pub extra_files: Vec<PathBuf>,
    pub light: bool,
    /// Development aid: once the first view has rendered, save it as a PNG
    /// and quit.
    pub screenshot: Option<PathBuf>,
    pub page: Option<u32>,
    pub zoom: Option<f32>,
    /// `outline`, `pages` or `hidden`.
    pub sidebar: Option<String>,
    /// Development aid: start with the whole document selected.
    pub select_all: bool,
    /// Show the print dialog as soon as the document has loaded.
    pub print: bool,
    /// Development aid: start with the find bar open on this query.
    pub find: Option<String>,
    /// Development aid: once the first view has rendered, scroll down for
    /// this many frames, report how they went to the trace, and quit.
    pub scroll_test: Option<u32>,
    /// Device pixels per logical pixel on the display the window is likely
    /// to open on, when that can be told before there is a window.
    pub scale_factor: Option<f32>,
    /// Development aid: start in the thumbnail organizer.
    pub organizer: bool,
    /// Development aid: open at a specific logical window size.
    pub window_size: Option<Size>,
    /// Development aid: override the platform window chrome layout (`win` / `mac`).
    pub chrome: Option<theme::ChromeStyle>,
    /// Development aid: populate sample tabs to preview the multi-tab bar UI.
    pub demo_tabs: bool,
    /// Open in a fresh independent window instead of activating an existing instance.
    pub new_window: bool,
}

impl Options {
    /// Interactive file launches reuse an existing window holding the same PDF;
    /// automated print/benchmark/screenshot CLI modes and explicit `--new-window`
    /// launches stay isolated.
    pub fn should_reuse_existing_window(&self) -> bool {
        self.file.is_some()
            && !self.new_window
            && !self.print
            && self.screenshot.is_none()
            && self.scroll_test.is_none()
    }
}

/// Carries a value that cannot be cloned through a message, which must be.
pub struct Once<T>(Arc<Mutex<Option<T>>>);

impl<T> Once<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(Some(value))))
    }

    pub fn take(&self) -> Option<T> {
        self.0.lock().ok()?.take()
    }
}

impl<T> Clone for Once<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> std::fmt::Debug for Once<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Once")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UndoEntry {
    PageEdit,
    Annotation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Reader,
    Organizer,
}

#[derive(Debug, Clone, Copy)]
pub enum WindowAction {
    Minimize,
    Maximize,
    Close,
}

#[derive(Debug, Clone)]
enum LeaveAction {
    CloseDocument,
    CloseTab(usize),
    Close,
}

pub(crate) struct Opening {
    request: u64,
    path: PathBuf,
}

struct PendingEdit {
    request: u64,
    doc: u64,
    imported: bool,
    previous: EditHistory,
    animation: Option<EditAnimation>,
    focus: Option<u32>,
    selection: Vec<u32>,
}

struct PendingJob {
    request: u64,
    doc: u64,
    kind: JobKind,
    path: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub enum LeaveChoice {
    Save,
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarControl {
    Open,
    Undo,
    Redo,
    Sidebar,
    Reader,
    DoublePage,
    Organizer,
    Zoom,
    FitWidth,
    FitPage,
    Grid,
    RotateLeft,
    RotateRight,
    Extract,
    Delete,
    Annotate,
    Search,
    Print,
    Compress,
    Export,
    Theme,
    Minimize,
    Maximize,
    Close,
    NavBack,
    NavForward,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The engine has events waiting.
    Engine,
    /// Another launch asked this window to focus an already-open document.
    ExternalActivate(crate::instance::ActivationCommand),
    /// Native macOS application menu bar action.
    MenuCommand(macos_menu::MenuCommand),
    Viewer(Interaction),
    Annotation(AnnotationMessage),
    SetView(ViewMode),
    SetReadingLayout(bool),
    ToggleImmersive,
    PresentationMouseMoved,
    OrganizerFrame {
        size: Size,
        bounds: Rectangle,
        animating: bool,
    },
    OrganizerScrolled(f32),
    OrganizerScrolledTo(f32),
    OrganizerClicked {
        slot: u32,
        modifiers: keyboard::Modifiers,
        double_click: bool,
    },
    OrganizerDrag {
        source: u32,
        slot: u32,
        scroll: f32,
        commit: bool,
    },
    SidebarPagesFrame {
        size: Size,
        bounds: Rectangle,
        animating: bool,
    },
    SidebarPageClicked {
        source: u32,
    },
    SidebarPageDrag {
        source: u32,
        slot: u32,
        scroll: f32,
        commit: bool,
    },
    SidebarPagesScrolled(f32),
    SidebarWheel(f32),
    SidebarStopWheel,
    SidebarResize(sidebar::Resize),
    GridSize(f32),
    DragWindow,
    WindowSize(Size),
    WindowAction(WindowAction),
    WindowMaximized {
        revision: u64,
        maximized: bool,
    },
    OpenDialog,
    Open(Option<PathBuf>),
    ToggleSidebar,
    ShowTab(sidebar::Tab),
    ToggleOutline(usize),
    GoTo(u32),
    NavigateBack,
    NavigateForward,
    SidebarScrolled(scrollable::Viewport),
    PageInput(String),
    PageSubmit,
    ZoomTo(f32),
    ZoomReset,
    Fit(Fit),
    Undo,
    Redo,
    Rotate(i8),
    DeletePages,
    Extract,
    ExtractTo {
        doc: u64,
        serial: u64,
        path: Option<PathBuf>,
        pages: Vec<u32>,
    },
    Save,
    SaveAs,
    CloseDocument,
    SaveTo {
        doc: u64,
        serial: u64,
        path: Option<PathBuf>,
    },
    Compact,
    DialogClose,
    LeaveChoice(LeaveChoice),
    DialogIgnore,
    DialogConfirm,
    DialogFormat(dialog::ExportFormat),
    DialogScope(dialog::ExportScope),
    DialogScale(f32),
    DialogImagePdf(bool),
    DialogDpi(f32),
    DialogQuality(u8),
    DialogDestination {
        doc: u64,
        serial: u64,
        operation: dialog::Operation,
        pages: Option<Vec<u32>>,
        path: Option<PathBuf>,
    },
    ToggleMore,
    SetRecentMenu(bool),
    OpenRecent(PathBuf),
    ClearRecentFiles,
    Export,
    Print,
    PrintOwner {
        owner: isize,
        doc: u64,
        serial: u64,
    },
    PrintTarget {
        doc: u64,
        serial: u64,
        target: Once<Result<Option<print::Target>, String>>,
    },
    SetTheme(ThemeMode),
    SystemThemeChanged(iced::theme::Mode),
    SetLanguage(Language),
    ShowSettings,
    ShowAbout,
    ShowHiddenOptions,
    SetChromeStyle(theme::ChromeStyle),
    SetFontRendering(FontRendering),
    SetWheelBehavior(WheelBehavior),
    SetAccentStyle(AccentStyle),
    ToggleRemember,
    ToggleOpenInTabs,
    WindowFocus(bool),
    OpenExternal(PathBuf),
    ClearReading,
    OpenProject(bool),
    DefaultPdf,
    DefaultPdfResult(Result<(), String>),
    Find,
    FindInput(String),
    /// Enter in the find field.
    FindSubmit,
    FindStep(i8),
    Escape,
    Key(keyboard::Event),
    FileDropped(PathBuf),
    FileHovered(PathBuf),
    FileHoverLeft,
    ExternalPoll,
    ExternalPosition(Option<Point>),
    DropAt {
        path: PathBuf,
        point: Option<Point>,
    },
    ScaleFactor(f32),
    ToolbarHover {
        control: ToolbarControl,
        hovered: bool,
    },
    Tick(Instant),
    Animate(Instant),
    /// A frame of the scroll test.
    Frame(Instant),
    DismissToast,
    /// UI-agnostic direct tab selection (available for future non-drag tab layouts).
    #[allow(dead_code)]
    SelectTab(usize),
    CloseTab(usize),
    StepTab(i8),
    TabHover {
        index: usize,
        hovered: bool,
    },
    TabPress(usize),
    TabDragMove(Point),
    TabDragRelease,
    MergeAllWindows,
    Screenshot(Once<window::Screenshot>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub tone: Tone,
    /// `None` while the work it reports on is still running.
    pub expires: Option<Instant>,
    pub progress: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditKind {
    Rotate,
    Delete,
}

pub(crate) struct PageEditAnimation {
    pub from_slot: u32,
    pub to_slot: Option<u32>,
    pub turns: i8,
    pub snapshot: PageSnapshot,
}

pub(crate) struct EditTransform {
    pub center: Point,
    pub angle: f32,
    pub scale: f32,
    pub opacity: f32,
}

pub(crate) struct EditAnimation {
    pub kind: EditKind,
    pub pages: Vec<PageEditAnimation>,
    pub sidebar_offset: f32,
    pub sidebar_tops: Vec<f32>,
    reader_rects: Vec<Rectangle>,
    old_page_count: u32,
    progress: Tween,
}

impl EditAnimation {
    fn new(
        kind: EditKind,
        pages: Vec<PageEditAnimation>,
        old_page_count: u32,
        sidebar_offset: f32,
        sidebar_tops: Vec<f32>,
        reader_rects: Vec<Rectangle>,
    ) -> Self {
        Self {
            kind,
            pages,
            sidebar_offset,
            sidebar_tops,
            reader_rects,
            old_page_count,
            progress: Tween::new(0.0),
        }
    }

    fn restart(&mut self) {
        let duration = match self.kind {
            EditKind::Rotate => Duration::from_millis(360),
            EditKind::Delete => Duration::from_millis(240),
        };
        self.progress.start(1.0, duration);
    }

    fn advance(&mut self, now: Instant) {
        self.progress.advance(now);
    }

    fn is_active(&self, now: Instant) -> bool {
        self.progress.value < self.progress.to || self.progress.is_active(now)
    }

    pub(crate) fn rotation(&self, slot: u32) -> Option<&PageEditAnimation> {
        (self.kind == EditKind::Rotate)
            .then(|| self.pages.iter().find(|page| page.to_slot == Some(slot)))
            .flatten()
    }

    pub(crate) fn previous_slot(&self, slot: u32) -> Option<u32> {
        if self.kind != EditKind::Delete {
            return None;
        }

        let mut previous = slot;
        for page in &self.pages {
            if page.from_slot <= previous {
                previous += 1;
            }
        }
        (previous < self.old_page_count).then_some(previous)
    }

    pub(crate) fn reader_rect(&self, slot: u32, target: Rectangle) -> Rectangle {
        let previous = match self.kind {
            EditKind::Rotate => slot,
            EditKind::Delete => self.previous_slot(slot).unwrap_or(slot),
        };
        let Some(old) = self.reader_rects.get(previous as usize) else {
            return target;
        };
        let progress = self.progress.value;

        Rectangle {
            x: old.x + (target.x - old.x) * progress,
            y: old.y + (target.y - old.y) * progress,
            width: old.width + (target.width - old.width) * progress,
            height: old.height + (target.height - old.height) * progress,
        }
    }

    pub(crate) fn transform(&self, page: &PageEditAnimation, target: Rectangle) -> EditTransform {
        let progress = self.progress.value;
        let old = page.snapshot.rect;
        let center = Point::new(
            old.center_x() + (target.center_x() - old.center_x()) * progress,
            old.center_y() + (target.center_y() - old.center_y()) * progress,
        );

        let (angle, scale, opacity) = match self.kind {
            EditKind::Rotate => {
                let angle = page.turns as f32 * std::f32::consts::FRAC_PI_2 * progress;
                let sin = angle.sin().abs();
                let cos = angle.cos().abs();
                let width = old.width * cos + old.height * sin;
                let height = old.width * sin + old.height * cos;
                let fit = (target.width / width.max(0.001)).min(target.height / height.max(0.001));
                (
                    angle,
                    1.0 + (fit - 1.0) * progress,
                    1.0 - 0.06 * (progress * std::f32::consts::PI).sin(),
                )
            }
            EditKind::Delete => (0.0, 1.0 - 0.08 * progress, 1.0 - progress),
        };

        EditTransform {
            center,
            angle,
            scale,
            opacity,
        }
    }

    pub(crate) fn draw_thumbnail(
        &self,
        frame: &mut canvas::Frame,
        page: &PageEditAnimation,
        target: Rectangle,
    ) {
        let Some(handle) = &page.snapshot.thumbnail else {
            return;
        };
        let transform = self.transform(page, target);
        let old = page.snapshot.rect;

        frame.with_save(|frame| {
            frame.translate(Vector::new(transform.center.x, transform.center.y));
            frame.rotate(iced::Radians(transform.angle));
            frame.scale(transform.scale);
            frame.translate(Vector::new(-old.center_x(), -old.center_y()));
            frame.draw_image(
                old,
                iced_image::Image::new(handle.clone()).opacity(transform.opacity),
            );
        });
    }
}

impl PageEditAnimation {
    pub(crate) fn has_image(&self) -> bool {
        !self.snapshot.tiles.is_empty() || self.snapshot.thumbnail.is_some()
    }
}

/// The find bar.
#[derive(Debug, Default)]
pub struct Find {
    pub open: bool,
    pub query: String,
    /// Identifies the latest search, so results of earlier ones are dropped.
    id: u64,
    pub searching: bool,
    /// The search stopped at the engine's limit: there are more matches.
    pub capped: bool,
}

impl Find {
    /// Identifies the find field for focus operations.
    pub const FIELD: &'static str = "find";
}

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
    undo_timeline: Vec<UndoEntry>,
    redo_timeline: Vec<UndoEntry>,
    annotation_consumed_press: bool,
    annotation_space_held: bool,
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
    window_state_revision: u64,
    window_shown: bool,
    last_menu_state: Option<macos_menu::MenuState>,
    pub page_input: String,
    pub find: Find,
    pub toast: Option<Toast>,
    pub opening: Option<Opening>,
    pub more_open: bool,
    pub recent_menu_open: bool,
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

/// Duration of the subtle toolbar hover response.
const TOOLBAR_HOVER_DURATION: Duration = Duration::from_millis(120);

/// Duration of a new tab smoothly expanding into the tab bar.
const TAB_WIDTH_ANIMATION: Duration = Duration::from_millis(200);

/// Duration of a closed tab smoothly collapsing out of the tab bar.
const TAB_CLOSE_ANIMATION: Duration = Duration::from_millis(160);

/// Duration of a dragged tab collapsing/re-expanding on tear-off and drag-back.
const TAB_DETACH_ANIMATION: Duration = Duration::from_millis(180);

/// Duration of displaced tabs sliding smoothly into their new slots during reorder.
const TAB_REORDER_ANIMATION: Duration = Duration::from_millis(160);

/// Pointer travel in logical pixels before a tab press becomes a drag gesture.
const TAB_DRAG_START_THRESHOLD: f32 = 6.0;

/// Distance outside the tab bar (in logical pixels) that triggers tear-off preview.
const TAB_DETACH_DISTANCE: f32 = 32.0;

/// Hysteresis distance (in logical pixels) inside which a torn-off tab snaps back.
const TAB_REATTACH_DISTANCE: f32 = 22.0;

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
        let mut app = Self {
            engine,
            events,
            waker,
            pending,
            viewer,
            view_mode: ViewMode::Reader,
            window_size: options.window_size.unwrap_or(WINDOW),
            view_transition: None,
            order: PageOrder::default(),
            edits: EditHistory::default(),
            viewer_order: PageOrder::default(),
            navigation: navigation::History::default(),
            organizer: organizer::State::default(),
            sidebar: sidebar::State::default(),
            annotation: AnnotationState::default(),
            undo_timeline: Vec::new(),
            redo_timeline: Vec::new(),
            annotation_consumed_press: false,
            annotation_space_held: false,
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
            window_state_revision: 0,
            window_shown: !cfg!(windows) || cfg!(test),
            last_menu_state: None,
            page_input: String::new(),
            find: Find::default(),
            toast: None,
            opening: None,
            more_open: false,
            recent_menu_open: false,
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
            - theme::sidebar_bottom_for(app.chrome_style))
        .max(0.0)
            - sidebar::header_height(app.chrome_style);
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
                scale,
                maximized,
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

    /// Height of the optional secondary toolbar row shown directly beneath the
    /// primary toolbar (e.g. the upcoming annotation tools bar). Returns `0.0`
    /// while hidden; wiring a toggle or tween here automatically shifts the
    /// top chrome background, content viewports, transitions, find bar, and
    /// Windows sidebar in lockstep.
    /// UI-agnostic view model for all open document tabs, consumed by macOS's
    /// floating tab bar and any future Windows tab UI layout.
    pub(crate) fn tab_entries(&self) -> Vec<ui::tabs::TabEntry> {
        self.tab_slots
            .iter()
            .enumerate()
            .map(|(idx, slot)| {
                let dirty = if idx == self.active_tab {
                    self.is_dirty() || slot.demo_dirty
                } else {
                    slot.is_dormant_dirty()
                };
                ui::tabs::TabEntry::new(slot.title.clone(), dirty).with_motion(
                    slot.width.value,
                    slot.closing,
                    slot.slide_x.value,
                )
            })
            .collect()
    }

    pub(crate) fn demo_tabs_enabled(&self) -> bool {
        self.options.demo_tabs
    }

    pub(crate) fn should_show_tab_bar(&self) -> bool {
        if self.immersive || self.presenting() {
            return false;
        }
        let live = self.live_tab_count();
        let has_animating_close = self
            .tab_slots
            .iter()
            .any(|slot| slot.closing && slot.width.value > 0.02);
        live > 1 || (live == 1 && has_animating_close)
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

    pub fn toolbar_hover(&self, control: ToolbarControl) -> f32 {
        if self.toolbar_hover_control == Some(control) {
            self.toolbar_hover_amount.value
        } else {
            0.0
        }
    }

    fn needs_animation_frames(&self, now: Instant) -> bool {
        self.dialog_motion.is_active(now)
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

    pub(crate) fn has_pending_engine_events(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    pub fn view(&self) -> Element<'_, Message> {
        trace::mark("first view");
        ui::view(self)
    }

    pub fn is_dirty(&self) -> bool {
        self.document().is_some() && (self.edits.dirty() || self.annotation.is_dirty())
    }

    pub(super) fn annotation_export_snapshot(
        &mut self,
    ) -> crate::annotation::rasterize::AnnotationExportSnapshot {
        if self.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        self.annotation
            .export_snapshot(self.viewer_order.as_sources(), |source| {
                self.edits.current().rotation_of(source)
            })
    }

    fn save_reading(&mut self) {
        if !self.remember_reading
            || self.reading_suppressed
            || self.is_dirty()
            || self.document_busy()
        {
            return;
        }
        let Some(doc) = self.document() else { return };
        if crate::formats::is_image(&doc.path) {
            return;
        }
        let path = doc.path.clone();
        let position = self.viewer.navigation_position();
        if let Some(record_path) = &self.reading_path {
            self.reading_store = crate::reading::Store::load(record_path);
        }
        if self.reading_store.set(&path, position.clone())
            && let Some(record_path) = &self.reading_path
        {
            match self.reading_store.save(record_path) {
                Ok(()) => trace::note(|| {
                    format!(
                        "reading saved: page={}, top={}",
                        position.page + 1,
                        position.top
                    )
                }),
                Err(error) => {
                    self.notify(
                        self.language.save_reading_error(&error.to_string()),
                        Tone::Error,
                    );
                }
            }
        }
    }

    fn close_more_menu(&mut self) {
        self.more_open = false;
        self.recent_menu_open = false;
    }

    fn record_recent(&mut self, path: PathBuf) {
        if self.options.screenshot.is_some() || self.options.scroll_test.is_some() {
            return;
        }
        if crate::preferences::record_recent_file(&mut self.recent_files, path) && !cfg!(test) {
            let _ = crate::preferences::save_recent_files(&self.recent_files);
        }
    }

    fn remove_recent(&mut self, path: &std::path::Path) {
        if crate::preferences::remove_recent_file(&mut self.recent_files, path) && !cfg!(test) {
            let _ = crate::preferences::save_recent_files(&self.recent_files);
        }
    }

    fn open(&mut self, path: PathBuf) {
        self.save_reading();
        self.reading_suppressed = false;
        self.view_transition = None;
        self.external_drop = file_drop::State::default();
        self.dialog = None;
        self.dialog_motion = Tween::new(0.0);
        self.dialog_serial += 1;
        self.edit_animation = None;
        self.sidebar_animating = false;
        self.organizer_animating = false;
        self.last_wanted = None;
        self.close_more_menu();
        let request = self.engine.open(path.clone(), Some(self.plan()));
        self.opening = Some(Opening { request, path });
        self.sync_active_tab_slot();
        self.sync_instance_documents();
    }

    fn spawn_tab_engine(&self) -> (Engine, std::sync::mpsc::Receiver<engine::Event>) {
        let (sender, events) = std::sync::mpsc::channel();
        let pending = self.pending.clone();
        let waker = self.waker.clone();
        let engine = Engine::spawn(move |event| {
            let _ = sender.send(event);
            if !pending.swap(true, Ordering::SeqCst) {
                let _ = waker.unbounded_send(());
            }
        });
        engine.set_lcd_text(self.hidden.font_rendering == FontRendering::Sharp);
        (engine, events)
    }

    fn sync_active_tab_slot(&mut self) {
        let active_info = self
            .document()
            .map(|doc| {
                (
                    tabs::title_for_path(&doc.path, Some(&doc.title)),
                    Some(doc.path.clone()),
                )
            })
            .or_else(|| {
                self.opening
                    .as_ref()
                    .map(|o| (tabs::title_for_path(&o.path, None), Some(o.path.clone())))
            });
        let Some((title, path)) = active_info else {
            return;
        };
        if self.tab_slots.is_empty() {
            self.tab_slots.push(tabs::TabSlot::active(title, path));
            self.active_tab = 0;
        } else if let Some(slot) = self.tab_slots.get_mut(self.active_tab)
            && (!self.options.demo_tabs || slot.path.is_some())
        {
            slot.title = title;
            slot.path = path;
        }
    }

    fn find_tab_by_path(&self, target: &Path) -> Option<usize> {
        for (idx, slot) in self.tab_slots.iter().enumerate() {
            if slot.closing {
                continue;
            }
            let path = if idx == self.active_tab {
                self.document()
                    .map(|doc| doc.path.as_path())
                    .or_else(|| self.opening_path().map(PathBuf::as_path))
                    .or(slot.path.as_deref())
            } else {
                slot.effective_path()
            };
            if let Some(p) = path
                && tabs::same_document_path(p, target)
            {
                return Some(idx);
            }
        }
        None
    }

    fn first_dirty_dormant_tab(&self) -> Option<usize> {
        self.tab_slots
            .iter()
            .enumerate()
            .find(|(idx, slot)| *idx != self.active_tab && !slot.closing && slot.is_dormant_dirty())
            .map(|(idx, _)| idx)
    }

    fn live_tab_count(&self) -> usize {
        self.tab_slots.iter().filter(|slot| !slot.closing).count()
    }

    fn advance_tab_animations(&mut self, now: Instant) {
        for slot in &mut self.tab_slots {
            slot.width.advance(now);
            slot.slide_x.advance(now);
        }
        if let Some(drag) = &mut self.tab_drag {
            drag.detach_morph.advance(now);
        }
        let mut removed_any = false;
        let mut idx = 0;
        while idx < self.tab_slots.len() {
            if self.tab_slots[idx].closing && self.tab_slots[idx].width.value <= 0.02 {
                self.tab_slots.remove(idx);
                if idx < self.active_tab {
                    self.active_tab = self.active_tab.saturating_sub(1);
                } else if self.active_tab >= self.tab_slots.len() {
                    self.active_tab = self.tab_slots.len().saturating_sub(1);
                }
                if let Some(drag) = &mut self.tab_drag {
                    if drag.index == idx {
                        self.tab_drag = None;
                    } else if idx < drag.index {
                        drag.index -= 1;
                    }
                }
                removed_any = true;
            } else {
                idx += 1;
            }
        }
        if removed_any {
            self.hovered_tab = None;
            self.sync_instance_documents();
        }
    }

    fn stash_active_tab(&mut self) -> tabs::TabSession {
        if self.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        self.annotation.cancel_drag();
        self.save_reading();

        let (fresh_engine, fresh_events) = self.spawn_tab_engine();
        let mut fresh_viewer = Viewer::default();
        fresh_viewer.set_wheel_zoom_default(self.hidden.wheel_behavior == WheelBehavior::Zoom);
        if let Some(scale) = self.options.scale_factor {
            fresh_viewer.set_scale_factor(scale);
        }

        tabs::TabSession {
            engine: std::mem::replace(&mut self.engine, fresh_engine),
            events: std::mem::replace(&mut self.events, fresh_events),
            viewer: std::mem::replace(&mut self.viewer, fresh_viewer),
            view_mode: std::mem::replace(&mut self.view_mode, ViewMode::Reader),
            order: std::mem::take(&mut self.order),
            edits: std::mem::take(&mut self.edits),
            viewer_order: std::mem::take(&mut self.viewer_order),
            navigation: std::mem::take(&mut self.navigation),
            organizer: std::mem::take(&mut self.organizer),
            sidebar_tab: std::mem::replace(&mut self.sidebar.tab, sidebar::Tab::Pages),
            annotation: std::mem::take(&mut self.annotation),
            undo_timeline: std::mem::take(&mut self.undo_timeline),
            redo_timeline: std::mem::take(&mut self.redo_timeline),
            page_input: std::mem::take(&mut self.page_input),
            find: std::mem::take(&mut self.find),
            opening: self.opening.take(),
            last_wanted: self.last_wanted.take(),
            reader_sidebar_open: std::mem::replace(&mut self.reader_sidebar_open, true),
            reading_suppressed: std::mem::replace(&mut self.reading_suppressed, false),
        }
    }

    fn restore_tab_session(&mut self, session: tabs::TabSession) -> Task<Message> {
        self.engine = session.engine;
        self.events = session.events;
        self.viewer = session.viewer;
        self.view_mode = session.view_mode;
        self.order = session.order;
        self.edits = session.edits;
        self.viewer_order = session.viewer_order;
        self.navigation = session.navigation;
        self.organizer = session.organizer;
        self.sidebar.tab = session.sidebar_tab;
        self.annotation = session.annotation;
        self.undo_timeline = session.undo_timeline;
        self.redo_timeline = session.redo_timeline;
        self.page_input = session.page_input;
        self.find = session.find;
        self.opening = session.opening;
        self.last_wanted = session.last_wanted;
        self.reader_sidebar_open = session.reader_sidebar_open;
        self.reading_suppressed = session.reading_suppressed;

        self.annotation_consumed_press = false;
        self.annotation_space_held = false;
        self.view_transition = None;
        self.edit_animation = None;
        self.external_drop = file_drop::State::default();
        self.close_more_menu();

        if let Some(doc) = self.document().cloned() {
            self.sidebar.update_document(&doc);
            self.sidebar.clamp_pages(&self.order, &self.viewer_order);
        } else {
            self.sidebar.clear_document();
        }
        self.sidebar.open = self.view_mode == ViewMode::Reader && self.reader_sidebar_open;
        self.motion.set_sidebar(self.sidebar.open);
        self.motion.set_annotation(self.annotation.mode_open);
        self.motion.set_find(self.find.open);
        self.sync_reader_viewport();
        self.refresh_page_input();
        self.sync_active_tab_slot();
        self.sync_instance_documents();
        let drain_task = self.drain();
        self.sync();
        Task::batch([drain_task, sidebar::reset_scroll()])
    }

    fn select_tab(&mut self, index: usize) -> Task<Message> {
        if index == self.active_tab
            || index >= self.tab_slots.len()
            || self.tab_slots[index].closing
        {
            return Task::none();
        }
        if self.document_busy() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再切换标签页",
                    "Please wait for the current operation to finish before switching tabs",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        let Some(next_session) = self.tab_slots[index].session.take() else {
            // Preview-only `--demo-tabs` slot without a live backing session.
            self.active_tab = index;
            return Task::none();
        };
        let old = self.active_tab;
        self.sync_active_tab_slot();
        let stashed = self.stash_active_tab();
        if let Some(slot) = self.tab_slots.get_mut(old) {
            slot.session = Some(stashed);
        }
        self.active_tab = index;
        self.hovered_tab = None;
        self.restore_tab_session(next_session)
    }

    fn step_tab(&mut self, delta: i8) -> Task<Message> {
        let live: Vec<usize> = self
            .tab_slots
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| (!slot.closing).then_some(idx))
            .collect();
        if live.len() <= 1 {
            return Task::none();
        }
        let pos = live
            .iter()
            .position(|&idx| idx == self.active_tab)
            .unwrap_or(0);
        let next_pos = if delta >= 0 {
            (pos + 1) % live.len()
        } else {
            (pos + live.len() - 1) % live.len()
        };
        self.select_tab(live[next_pos])
    }

    fn open_in_tab(&mut self, path: PathBuf) -> Task<Message> {
        if self.document_busy() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再打开文档",
                    "Please wait for the current operation to finish before opening documents",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        if let Some(existing) = self.find_tab_by_path(&path) {
            return self.select_tab(existing);
        }
        if self.document().is_none() && self.opening.is_none() {
            self.open(path);
            return Task::none();
        }

        // Preserve the user's PDF sidebar/double-page layout preference if the
        // new tab is opening a static image.
        if crate::formats::is_image(&path) {
            let sidebar = if self.view_mode == ViewMode::Organizer {
                self.reader_sidebar_open
            } else {
                self.sidebar.open
            };
            self.pdf_layout_before_image
                .get_or_insert((sidebar, self.viewer.is_double_page()));
        }

        // Stash the currently active document into its tab slot and open `path` in a new tab.
        self.sync_active_tab_slot();
        let old = self.active_tab;
        let stashed = self.stash_active_tab();
        if let Some(slot) = self.tab_slots.get_mut(old) {
            slot.session = Some(stashed);
        }
        let title = tabs::title_for_path(&path, None);
        let mut slot = tabs::TabSlot::active(title, Some(path.clone()));
        if !cfg!(test) && !self.tab_slots.is_empty() {
            slot.width.start(1.0, TAB_WIDTH_ANIMATION);
        }
        self.tab_slots.push(slot);
        self.active_tab = self.tab_slots.len() - 1;
        self.hovered_tab = None;
        self.tab_drag = None;
        self.annotation_consumed_press = false;
        self.annotation_space_held = false;
        self.motion.set_annotation(false);
        self.motion.set_find(false);
        self.sidebar.clear_document();
        self.organizer.set_document(0);
        self.sync_reader_viewport();
        self.open(path);
        sidebar::reset_scroll()
    }

    fn request_close_tab(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        if self.document_busy() || self.opening.is_some() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再关闭标签页",
                    "Please wait for the current operation to finish before closing tabs",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        // Preview-only `--demo-tabs` slot: collapse smoothly (or remove in tests).
        if self.options.demo_tabs && self.tab_slots[index].path.is_none() {
            return self.close_tab_now(index);
        }

        let dirty = if index == self.active_tab {
            self.is_dirty()
        } else {
            self.tab_slots[index].is_dormant_dirty()
        };
        if dirty {
            let switch_task = if index != self.active_tab {
                self.select_tab(index)
            } else {
                Task::none()
            };
            let leave_task = self.request_leave(LeaveAction::CloseTab(self.active_tab));
            return Task::batch([switch_task, leave_task]);
        }
        self.close_tab_now(index)
    }

    fn close_tab_now(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        if self.live_tab_count() <= 1 {
            if self.options.demo_tabs && self.tab_slots[index].path.is_none() {
                self.tab_slots.clear();
                self.active_tab = 0;
                self.hovered_tab = None;
                self.tab_drag = None;
                return Task::none();
            }
            return self.close_current_document();
        }

        self.hovered_tab = None;
        self.tab_drag = None;

        if cfg!(test) {
            if index != self.active_tab {
                self.tab_slots.remove(index);
                if index < self.active_tab {
                    self.active_tab -= 1;
                }
                self.sync_instance_documents();
                return Task::none();
            }
            self.save_reading();
            self.tab_slots.remove(index);
            let next = index.min(self.tab_slots.len() - 1);
            self.active_tab = next;
            return if let Some(session) = self.tab_slots[next].session.take() {
                self.restore_tab_session(session)
            } else {
                self.close_current_document()
            };
        }

        if index != self.active_tab {
            self.tab_slots[index].session = None;
            self.tab_slots[index].closing = true;
            self.tab_slots[index]
                .width
                .retarget(0.0, TAB_CLOSE_ANIMATION);
            self.sync_instance_documents();
            return Task::none();
        }

        self.save_reading();
        let next = self.nearest_live_tab(index);
        self.tab_slots[index].session = None;
        self.tab_slots[index].closing = true;
        self.tab_slots[index]
            .width
            .retarget(0.0, TAB_CLOSE_ANIMATION);

        let Some(next) = next else {
            return self.close_current_document();
        };
        self.active_tab = next;
        if let Some(session) = self.tab_slots[next].session.take() {
            self.restore_tab_session(session)
        } else {
            // Preview-only `--demo-tabs` slot.
            self.sync_instance_documents();
            Task::none()
        }
    }

    fn nearest_live_tab(&self, excluding: usize) -> Option<usize> {
        ((excluding + 1)..self.tab_slots.len())
            .find(|&idx| !self.tab_slots[idx].closing)
            .or_else(|| {
                (0..excluding)
                    .rev()
                    .find(|&idx| !self.tab_slots[idx].closing)
            })
    }

    fn tab_press(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        let select_task = if index != self.active_tab {
            self.select_tab(index)
        } else {
            Task::none()
        };
        self.tab_drag = Some(tabs::TabDrag {
            index,
            start: None,
            current: None,
            grab_offset_x: None,
            moved: false,
            detached: false,
            detach_morph: Tween::new(0.0),
        });
        select_task
    }

    fn tab_drag_move(&mut self, position: Point) {
        let Some(mut drag) = self.tab_drag else {
            return;
        };
        if drag.index >= self.tab_slots.len() || self.tab_slots[drag.index].closing {
            self.tab_drag = None;
            return;
        }
        let start = *drag.start.get_or_insert(position);
        drag.current = Some(position);
        if drag.grab_offset_x.is_none() {
            let live_indices: Vec<usize> = self
                .tab_slots
                .iter()
                .enumerate()
                .filter_map(|(idx, slot)| (!slot.closing).then_some(idx))
                .collect();
            if let Some(cur_pos) = live_indices.iter().position(|&idx| idx == drag.index)
                && !live_indices.is_empty()
            {
                let rect = ui::tabs::bar_rect(self, self.window_size.width);
                let inner_x = rect.x + theme::TAB_BAR_INSET + 1.0;
                let inner_w = (rect.width - theme::TAB_BAR_INSET * 2.0 - 2.0).max(60.0);
                let slot_w = inner_w / live_indices.len() as f32;
                let slot_left = inner_x + slot_w * cur_pos as f32;
                drag.grab_offset_x = Some((position.x - slot_left).clamp(0.0, slot_w));
            }
        }
        if !drag.moved && start.distance(position) >= TAB_DRAG_START_THRESHOLD {
            drag.moved = true;
            self.hovered_tab = None;
        }

        if drag.moved && self.live_tab_count() >= 2 {
            let rect = ui::tabs::bar_rect(self, self.window_size.width);
            let outside = distance_outside_rect(position, rect);
            if !drag.detached && outside > TAB_DETACH_DISTANCE {
                drag.detached = true;
                drag.detach_morph.retarget(1.0, TAB_DETACH_ANIMATION);
                self.tab_slots[drag.index]
                    .width
                    .retarget(0.0, TAB_DETACH_ANIMATION);
            } else if drag.detached && outside < TAB_REATTACH_DISTANCE {
                drag.detached = false;
                drag.detach_morph.retarget(0.0, TAB_DETACH_ANIMATION);
                self.tab_slots[drag.index]
                    .width
                    .retarget(1.0, TAB_DETACH_ANIMATION);
            }

            if !drag.detached {
                let live_indices: Vec<usize> = self
                    .tab_slots
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, slot)| (!slot.closing).then_some(idx))
                    .collect();
                if live_indices.len() >= 2
                    && let Some(cur_pos) = live_indices.iter().position(|&idx| idx == drag.index)
                {
                    let inner_w = (rect.width - theme::TAB_BAR_INSET * 2.0 - 2.0).max(60.0);
                    let slot_w = (inner_w / live_indices.len() as f32).max(1.0);
                    let rel_x = (position.x - rect.x).clamp(0.0, (rect.width - 1.0).max(0.0));
                    let target_pos = ((rel_x / (rect.width / live_indices.len() as f32).max(1.0))
                        .floor() as usize)
                        .min(live_indices.len() - 1);
                    if target_pos != cur_pos {
                        let target_slot_idx = live_indices[target_pos];
                        let moved_slot = self.tab_slots.remove(drag.index);
                        self.tab_slots.insert(target_slot_idx, moved_slot);

                        // FLIP slide animation: offset each displaced tab by its
                        // previous position delta and smoothly tween back to 0.0.
                        if drag.index < target_slot_idx {
                            for slot in &mut self.tab_slots[drag.index..target_slot_idx] {
                                if !slot.closing {
                                    slot.slide_x.value += slot_w;
                                    slot.slide_x.retarget(0.0, TAB_REORDER_ANIMATION);
                                }
                            }
                        } else {
                            for slot in &mut self.tab_slots[(target_slot_idx + 1)..=drag.index] {
                                if !slot.closing {
                                    slot.slide_x.value -= slot_w;
                                    slot.slide_x.retarget(0.0, TAB_REORDER_ANIMATION);
                                }
                            }
                        }

                        if self.active_tab == drag.index {
                            self.active_tab = target_slot_idx;
                        } else if drag.index < self.active_tab && self.active_tab <= target_slot_idx
                        {
                            self.active_tab -= 1;
                        } else if target_slot_idx <= self.active_tab && self.active_tab < drag.index
                        {
                            self.active_tab += 1;
                        }
                        drag.index = target_slot_idx;
                        self.sync_instance_documents();
                    }
                }
            }
        }
        self.tab_drag = Some(drag);
    }

    fn tab_drag_release(&mut self) -> Task<Message> {
        let Some(drag) = self.tab_drag.take() else {
            return Task::none();
        };
        if drag.detached {
            return self.detach_tab_to_window(drag.index);
        }
        if drag.moved
            && let Some(cursor) = drag.current
            && let Some(grab_x) = drag.grab_offset_x
        {
            let live_indices: Vec<usize> = self
                .tab_slots
                .iter()
                .enumerate()
                .filter_map(|(idx, slot)| (!slot.closing).then_some(idx))
                .collect();
            if live_indices.len() >= 2
                && let Some(cur_pos) = live_indices.iter().position(|&idx| idx == drag.index)
            {
                let rect = ui::tabs::bar_rect(self, self.window_size.width);
                let inner_x = rect.x + theme::TAB_BAR_INSET + 1.0;
                let inner_w = (rect.width - theme::TAB_BAR_INSET * 2.0 - 2.0).max(60.0);
                let slot_w = inner_w / live_indices.len() as f32;
                let base_left = slot_w * cur_pos as f32;
                let clamped_left =
                    (cursor.x - inner_x - grab_x).clamp(0.0, (inner_w - slot_w).max(0.0));
                let dx = clamped_left - base_left;
                if dx.abs() > 0.5
                    && let Some(slot) = self.tab_slots.get_mut(drag.index)
                {
                    slot.slide_x = Tween::new(dx);
                    slot.slide_x.retarget(0.0, TAB_REORDER_ANIMATION);
                }
            }
        }
        if let Some(slot) = self.tab_slots.get_mut(drag.index)
            && !slot.closing
        {
            slot.width.retarget(1.0, TAB_DETACH_ANIMATION);
        }
        Task::none()
    }

    fn detach_tab_to_window(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len()
            || self.tab_slots[index].closing
            || self.live_tab_count() <= 1
        {
            if let Some(slot) = self.tab_slots.get_mut(index)
                && !slot.closing
            {
                slot.width.retarget(1.0, TAB_DETACH_ANIMATION);
            }
            return Task::none();
        }
        if self.document_busy() {
            self.tab_slots[index]
                .width
                .retarget(1.0, TAB_DETACH_ANIMATION);
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再拖出标签页",
                    "Please wait for the current operation to finish before detaching tabs",
                ),
                Tone::Info,
            );
            return Task::none();
        }

        let dirty = if index == self.active_tab {
            self.is_dirty()
        } else {
            self.tab_slots[index].is_dormant_dirty()
        };
        if dirty {
            self.tab_slots[index]
                .width
                .retarget(1.0, TAB_DETACH_ANIMATION);
            self.notify(
                self.language.pick(
                    "请先保存当前标签页的修改后再拖出为独立窗口",
                    "Save changes before detaching this tab into a new window",
                ),
                Tone::Info,
            );
            return Task::none();
        }

        let (path, page) = if index == self.active_tab {
            (
                self.document()
                    .map(|doc| doc.path.clone())
                    .or_else(|| self.opening_path().cloned())
                    .or_else(|| self.tab_slots[index].path.clone()),
                self.viewer
                    .document()
                    .map(|_| self.viewer.navigation_position().page + 1),
            )
        } else {
            (
                self.tab_slots[index]
                    .effective_path()
                    .map(Path::to_path_buf),
                self.tab_slots[index].session.as_ref().and_then(|session| {
                    session
                        .viewer
                        .document()
                        .map(|_| session.viewer.navigation_position().page + 1)
                }),
            )
        };

        if let Some(path) = path {
            if !cfg!(test)
                && let Err(error) =
                    spawn_detached_window(&path, page, self.options.chrome, self.options.light)
            {
                self.tab_slots[index]
                    .width
                    .retarget(1.0, TAB_DETACH_ANIMATION);
                self.notify(
                    format!(
                        "{}{error}",
                        self.language
                            .pick("无法打开独立窗口：", "Could not open a new window: ")
                    ),
                    Tone::Error,
                );
                return Task::none();
            }
        } else if !self.options.demo_tabs {
            self.tab_slots[index]
                .width
                .retarget(1.0, TAB_DETACH_ANIMATION);
            return Task::none();
        }

        // Remove the detached tab immediately so a 2-tab bar collapses cleanly
        // into a single-document window without an extra fade delay.
        self.hovered_tab = None;
        if index != self.active_tab {
            self.tab_slots.remove(index);
            if index < self.active_tab {
                self.active_tab -= 1;
            }
            self.sync_reader_viewport();
            self.sync_instance_documents();
            return Task::none();
        }

        self.save_reading();
        let next_before_remove = self.nearest_live_tab(index);
        self.tab_slots.remove(index);
        let Some(raw_next) = next_before_remove else {
            return self.close_current_document();
        };
        let next = if raw_next > index {
            raw_next - 1
        } else {
            raw_next
        };
        self.active_tab = next;
        if let Some(session) = self.tab_slots[next].session.take() {
            self.restore_tab_session(session)
        } else {
            self.sync_instance_documents();
            Task::none()
        }
    }

    /// Opens `path` in a dormant background tab without switching away from the
    /// currently visible document (used for multi-file drag-and-drop batches,
    /// multi-file CLI launches, and "Merge All Windows").
    fn open_in_background_tab(&mut self, path: PathBuf) {
        if self.find_tab_by_path(&path).is_some() {
            return;
        }
        if self.document().is_none() && self.opening.is_none() {
            self.open(path);
            return;
        }
        self.sync_active_tab_slot();
        let (engine, events) = self.spawn_tab_engine();
        let request = engine.open(path.clone(), Some(self.plan()));
        let mut viewer = Viewer::default();
        viewer.set_wheel_zoom_default(self.hidden.wheel_behavior == WheelBehavior::Zoom);
        if let Some(scale) = self.options.scale_factor {
            viewer.set_scale_factor(scale);
        }
        let session = tabs::TabSession {
            engine,
            events,
            viewer,
            view_mode: ViewMode::Reader,
            order: PageOrder::default(),
            edits: EditHistory::default(),
            viewer_order: PageOrder::default(),
            navigation: navigation::History::default(),
            organizer: organizer::State::default(),
            sidebar_tab: sidebar::Tab::Pages,
            annotation: AnnotationState::default(),
            undo_timeline: Vec::new(),
            redo_timeline: Vec::new(),
            page_input: String::new(),
            find: Find::default(),
            opening: Some(Opening {
                request,
                path: path.clone(),
            }),
            last_wanted: None,
            reader_sidebar_open: self.reader_sidebar_open,
            reading_suppressed: false,
        };
        let title = tabs::title_for_path(&path, None);
        let mut slot = tabs::TabSlot::active(title, Some(path));
        slot.session = Some(session);
        if !cfg!(test) && !self.tab_slots.is_empty() {
            slot.width.start(1.0, TAB_WIDTH_ANIMATION);
        }
        self.tab_slots.push(slot);
        self.sync_instance_documents();
    }

    fn merge_all_windows(&mut self) -> Task<Message> {
        let paths = crate::instance::collect_other_windows_for_merge();
        if paths.is_empty() {
            return Task::none();
        }
        for path in paths {
            self.open_in_background_tab(path);
        }
        self.sync_instance_documents();
        Task::none()
    }

    fn sync_instance_documents(&self) {
        let mut paths = Vec::new();
        if let Some(doc) = self.document() {
            paths.push(doc.path.as_path());
        }
        if let Some(opening) = self.opening_path() {
            paths.push(opening);
        }
        for (idx, slot) in self.tab_slots.iter().enumerate() {
            if idx != self.active_tab
                && !slot.closing
                && let Some(path) = slot.effective_path()
            {
                paths.push(path);
            }
        }
        crate::instance::set_open_documents(paths);
    }

    /// Focuses an already-open document matching `document_key`, switching to
    /// its tab when open in a dormant slot.
    fn focus_open_document(&mut self, document_key: &str) -> bool {
        if self
            .document()
            .is_some_and(|doc| crate::instance::normalize_document_key(&doc.path) == document_key)
            || self
                .opening_path()
                .is_some_and(|path| crate::instance::normalize_document_key(path) == document_key)
        {
            return true;
        }
        if let Some(idx) = self.tab_slots.iter().enumerate().find_map(|(idx, slot)| {
            (idx != self.active_tab)
                .then(|| slot.effective_path())
                .flatten()
                .filter(|path| crate::instance::normalize_document_key(path) == document_key)
                .map(|_| idx)
        }) {
            let _ = self.select_tab(idx);
            return true;
        }
        false
    }

    /// Works out what a document about to be opened will be asked for
    /// first, by laying it out in a view the shape of this one.
    fn plan(&self) -> engine::Plan {
        let mut options = self.options.clone();
        let viewport = self.viewer.viewport();
        let scale_factor = self.viewer.scale_factor();
        let (open, height, width) = (self.sidebar.open, self.sidebar.height, self.sidebar.width);
        let organizer = self.view_mode == ViewMode::Organizer;
        let double_page = self.viewer.is_double_page();
        let remember = self.remember_reading;
        let reading_path = self.reading_path.clone();

        Box::new(move |doc| {
            let mut viewer = Viewer::default();
            let mut sidebar = sidebar::State::default();

            viewer.set_double_page(double_page);
            viewer.set_scale_factor(scale_factor);
            viewer.set_viewport(viewport);
            sidebar.open = open;
            sidebar.height = height;
            sidebar.width = width;

            let position = if remember
                && !crate::formats::is_image(&doc.path)
                && options.page.is_none()
                && options.zoom.is_none()
                && options.screenshot.is_none()
            {
                reading_path
                    .as_ref()
                    .and_then(|path| crate::reading::Store::load(path).get(&doc.path))
            } else {
                None
            };
            present(&mut viewer, &mut sidebar, &mut options, doc.clone());
            if let Some(position) = position {
                viewer.restore_reading_position(&position);
            }

            let mut order = PageOrder::default();
            order.reset(viewer.page_count());
            let thumbnails = sidebar_thumbnails(&sidebar, &order, &order);

            if organizer && !crate::formats::is_image(&doc.path) {
                let mut pages: Vec<u32> = (0..viewer.page_count().min(12)).collect();
                pages.extend(thumbnails);
                pages.sort_unstable();
                pages.dedup();
                viewer.wanted_thumbnails(&pages)
            } else {
                reader_wanted(&mut viewer, &thumbnails)
            }
        })
    }

    /// Takes in everything the engine has produced since last asked.
    fn drain(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();

        loop {
            while let Ok(event) = self.events.try_recv() {
                tasks.push(self.engine_event(event));
            }

            // Re-arm the waker with a full barrier, then check once more so a
            // concurrent send cannot slip past without either being drained
            // here or observing `pending == false` and queueing a wakeup.
            self.pending.swap(false, Ordering::SeqCst);

            match self.events.try_recv() {
                Ok(event) => tasks.push(self.engine_event(event)),
                Err(_) => break,
            }
        }

        Task::batch(tasks)
    }

    fn notify(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some(Toast {
            text: text.into(),
            tone,
            expires: Some(
                Instant::now()
                    + Duration::from_millis(if tone == Tone::Error { 6000 } else { 2600 }),
            ),
            progress: None,
        });
    }

    /// Goes where a link leads.
    fn follow(&mut self, target: Target) {
        // What the press that clicked the link began to select.
        self.viewer.clear_selection();

        match target {
            Target::Page { page, top } => self.jump(navigation::Destination::Link { page, top }),
            Target::Uri(uri) => {
                self.set_view(ViewMode::Reader);
                match web::Address::parse(&uri) {
                    Some(address) => {
                        self.notify(self.language.opening_link(address.place()), Tone::Info);
                        address.open();
                    }
                    None => self.notify(
                        self.language.pick(
                            "Folio Flow 仅支持打开网页和电子邮件链接。",
                            "Folio Flow only supports opening web and email links.",
                        ),
                        Tone::Error,
                    ),
                }
            }
        }
    }

    fn update_drop_target(&mut self, point: Option<Point>, autoscroll: bool) {
        let previous = self.external_drop.target;
        self.external_drop.target = None;
        if self.document().is_none() || self.document_busy() || self.dialog.is_some() {
            return;
        }
        let Some(point) = point else {
            return;
        };
        if self.sidebar.open
            && self.sidebar.tab == sidebar::Tab::Pages
            && self.sidebar.drop_bounds.contains(point)
        {
            let local = point - self.sidebar.drop_bounds.position();
            if autoscroll {
                let height = self.sidebar.drop_bounds.height;
                let delta = if local.y < 26.0 {
                    -10.0
                } else if local.y > height - 26.0 {
                    10.0
                } else {
                    0.0
                };
                self.sidebar
                    .scroll_for_insertion(delta, &self.order, &self.viewer_order);
            }
            let slot = self.sidebar.insertion_slot(
                local.y,
                &self.order,
                &self.viewer_order,
                previous
                    .filter(|target| target.zone == file_drop::Zone::Sidebar)
                    .map(|target| target.slot),
            );
            self.external_drop.target = Some(file_drop::Target {
                zone: file_drop::Zone::Sidebar,
                slot,
            });
        } else if self.view_mode == ViewMode::Organizer
            && self.organizer.drop_bounds.contains(point)
        {
            let local = point - self.organizer.drop_bounds.position();
            if autoscroll {
                let height = self.organizer.drop_bounds.height;
                let delta = if local.y < 28.0 {
                    -10.0
                } else if local.y > height - 28.0 {
                    10.0
                } else {
                    0.0
                };
                self.organizer
                    .scroll_by(delta, self.viewer.page_count() + 1);
            }
            self.external_drop.target = Some(file_drop::Target {
                zone: file_drop::Zone::Organizer,
                slot: self.organizer.insertion_slot(
                    Point::new(local.x, local.y),
                    self.viewer.page_count(),
                    previous
                        .filter(|target| target.zone == file_drop::Zone::Organizer)
                        .map(|target| target.slot),
                ),
            });
        }
    }

    fn request_open(&mut self, path: PathBuf) -> Task<Message> {
        if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
            return Task::none();
        }
        self.open_in_tab(path)
    }

    fn request_leave(&mut self, action: LeaveAction) -> Task<Message> {
        if self.document_busy() || self.opening.is_some() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再关闭或切换文档",
                    "Please wait for the current operation to finish before closing or switching documents",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        if self.is_dirty() {
            self.show_dialog(dialog::Kind::Leave);
            self.leave_action = Some(action);
            return Task::none();
        }
        if matches!(action, LeaveAction::Close)
            && let Some(dirty_idx) = self.first_dirty_dormant_tab()
        {
            let switch_task = self.select_tab(dirty_idx);
            self.show_dialog(dialog::Kind::Leave);
            self.leave_action = Some(action);
            return switch_task;
        }
        self.finish_leave(action)
    }

    fn finish_leave(&mut self, action: LeaveAction) -> Task<Message> {
        self.leave_action = None;
        self.leave_after_save = false;
        match action {
            LeaveAction::CloseDocument => {
                if self.tab_slots.len() > 1 {
                    self.close_tab_now(self.active_tab)
                } else {
                    self.close_current_document()
                }
            }
            LeaveAction::CloseTab(index) => self.close_tab_now(index),
            LeaveAction::Close => {
                if let Some(dirty_idx) = self.first_dirty_dormant_tab() {
                    let switch_task = self.select_tab(dirty_idx);
                    self.show_dialog(dialog::Kind::Leave);
                    self.leave_action = Some(LeaveAction::Close);
                    return switch_task;
                }
                self.save_reading();
                crate::instance::unregister_current_window();
                window::oldest()
                    .and_then(window::close::<Message>)
                    .discard()
            }
        }
    }

    /// Closes the currently active document without exiting the application.
    ///
    /// In single-document windows this releases the engine session and returns
    /// to the welcome screen; future multi-tab builds can remove only the
    /// active tab and activate a remaining tab here when one exists.
    fn restore_pdf_layout(&mut self) {
        if let Some((sidebar, double)) = self.pdf_layout_before_image.take() {
            self.reader_sidebar_open = sidebar;
            self.sidebar.open = sidebar && self.view_mode == ViewMode::Reader;
            self.motion.set_sidebar(self.sidebar.open);
            self.viewer.set_double_page(double);
        }
    }

    fn close_current_document(&mut self) -> Task<Message> {
        if self.document().is_none() {
            return Task::none();
        }
        self.save_reading();
        self.engine.close();
        self.restore_pdf_layout();
        self.viewer.clear_document();
        self.sidebar.clear_document();
        self.organizer.set_document(0);
        self.annotation.clear_document();
        self.undo_timeline.clear();
        self.redo_timeline.clear();
        self.annotation_consumed_press = false;
        self.annotation_space_held = false;
        self.motion.set_annotation(false);
        if self.view_mode == ViewMode::Organizer {
            self.view_mode = ViewMode::Reader;
            self.sidebar.open = self.reader_sidebar_open;
            self.motion.set_sidebar(self.sidebar.open);
        }
        self.immersive = false;
        self.presentation = None;
        self.view_transition = None;
        self.order = PageOrder::default();
        self.edits = EditHistory::default();
        self.viewer_order = PageOrder::default();
        self.navigation.clear();
        self.page_input.clear();
        self.find = Find {
            id: self.find.id,
            ..Find::default()
        };
        self.toast = None;
        self.opening = None;
        self.close_more_menu();
        self.reading_suppressed = false;
        self.external_drop = file_drop::State::default();
        self.dialog = None;
        self.dialog_motion = Tween::new(0.0);
        self.dialog_serial += 1;
        self.estimate_revision += 1;
        self.leave_action = None;
        self.leave_after_save = false;
        self.pending_edit = None;
        self.pending_job = None;
        self.pending_print = None;
        self.edit_animation = None;
        self.sidebar_animating = false;
        self.organizer_animating = false;
        self.last_wanted = None;
        if !self.options.demo_tabs {
            self.tab_slots.clear();
            self.active_tab = 0;
            self.hovered_tab = None;
        }
        self.sync_reader_viewport();
        self.sync_instance_documents();
        sidebar::reset_scroll()
    }

    fn document(&self) -> Option<&Arc<DocInfo>> {
        self.viewer.document()
    }

    pub(crate) fn opening_path(&self) -> Option<&PathBuf> {
        self.opening.as_ref().map(|opening| &opening.path)
    }

    pub fn document_busy(&self) -> bool {
        self.pending_edit.is_some() || self.pending_job.is_some()
    }

    fn edit_slot(&self, source: u32) -> Option<u32> {
        self.edits.current().order.slot_of(source)
    }

    fn edit_source(&self, slot: u32) -> u32 {
        self.edits.current().order.source_at(slot)
    }

    fn viewer_slot(&self, source: u32) -> Option<u32> {
        self.viewer_order.slot_of(source)
    }

    fn viewer_source(&self, slot: u32) -> u32 {
        self.viewer_order.source_at(slot)
    }

    pub fn target_slots(&self) -> Vec<u32> {
        let count = self.viewer.page_count();
        match self.view_mode {
            ViewMode::Reader => {
                if count > 0 {
                    vec![self.current_page()]
                } else {
                    Vec::new()
                }
            }
            ViewMode::Organizer => {
                let mut slots: Vec<_> = self
                    .organizer
                    .selected
                    .iter()
                    .filter_map(|source| self.edit_slot(*source))
                    .collect();
                slots.sort_unstable();
                slots
            }
        }
    }

    pub fn can_delete(&self) -> bool {
        let targets = self.target_slots();
        !targets.is_empty() && targets.len() < self.viewer.page_count() as usize
    }

    fn selected_sources(&self) -> Vec<u32> {
        self.target_slots()
            .iter()
            .map(|slot| self.edit_source(*slot))
            .collect()
    }

    fn focus_source(&self) -> Option<u32> {
        match self.view_mode {
            ViewMode::Reader => (self.viewer.page_count() > 0).then(|| self.current_source()),
            ViewMode::Organizer => self.organizer.focused(),
        }
    }

    fn commit_edit(&mut self, next: EditState) {
        if self.document_busy() || self.opening.is_some() || self.document().is_none() {
            return;
        }

        if self.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        let _ = self.annotation.cancel_drag();
        self.annotation_space_held = false;
        if let Some((source, _)) = self.annotation.selected()
            && next.order.slot_of(source).is_none()
        {
            self.annotation.clear_selection();
        }

        let previous = self.edits.clone();
        let selection = self.selected_sources();
        let focus = self.focus_source();
        if self.edits.commit(next) {
            self.record_page_edit_undo();
            self.start_engine_edit(previous, selection, focus);
        }
    }

    fn capture_edit_animation(
        &self,
        previous: &EditHistory,
        next: &EditState,
    ) -> Option<EditAnimation> {
        let (kind, changes) = edit_changes(previous.current(), next);
        if changes.is_empty() {
            return None;
        }

        let pages: Vec<_> = changes
            .into_iter()
            .filter_map(|(from_slot, to_slot, turns)| {
                Some(PageEditAnimation {
                    from_slot,
                    to_slot,
                    turns,
                    snapshot: self.viewer.snapshot(from_slot)?,
                })
            })
            .collect();
        if pages.is_empty() {
            return None;
        }

        Some(EditAnimation::new(
            kind,
            pages,
            previous.current().order.as_sources().len() as u32,
            self.sidebar.offset,
            self.sidebar
                .page_tops(&previous.current().order, &previous.current().order),
            self.viewer.page_rects(),
        ))
    }

    fn start_engine_edit(
        &mut self,
        previous: EditHistory,
        selection: Vec<u32>,
        focus: Option<u32>,
    ) {
        self.view_transition = None;
        let Some(doc) = self.document().cloned() else {
            self.edits.restore(previous);
            return;
        };
        let state = self.edits.current().clone();
        let animation = self.capture_edit_animation(&previous, &state);
        let request = self.engine.apply_edit(engine::EditRequest {
            doc: doc.id,
            sources: state.order.as_sources().to_vec(),
            rotations: state.rotations().collect(),
        });
        self.pending_edit = Some(PendingEdit {
            request,
            doc: doc.id,
            imported: false,
            previous,
            animation,
            focus,
            selection,
        });
        self.close_more_menu();
    }

    fn undo_edit(&mut self) -> bool {
        if self.document_busy() || self.opening.is_some() {
            return false;
        }
        let previous = self.edits.clone();
        let selection = self.selected_sources();
        let focus = self.focus_source();
        if self.edits.undo() {
            self.start_engine_edit(previous, selection, focus);
            true
        } else {
            false
        }
    }

    fn redo_edit(&mut self) -> bool {
        if self.document_busy() || self.opening.is_some() {
            return false;
        }
        let previous = self.edits.clone();
        let selection = self.selected_sources();
        let focus = self.focus_source();
        if self.edits.redo() {
            self.start_engine_edit(previous, selection, focus);
            true
        } else {
            false
        }
    }

    fn set_scale_factor(&mut self, scale_factor: f32) {
        self.viewer.set_scale_factor(scale_factor);
        icon::set_scale_factor(scale_factor);
    }

    fn set_view(&mut self, mode: ViewMode) {
        self.change_view(mode, None);
    }

    fn change_view(&mut self, mode: ViewMode, double_page: Option<bool>) {
        if mode == self.view_mode
            && double_page.is_none_or(|double| double == self.viewer.is_double_page())
        {
            return;
        }
        let transition = ui::transition::Transition::capture(self);
        let focus = (self.view_mode == ViewMode::Organizer && mode == ViewMode::Reader)
            .then(|| {
                self.organizer
                    .focused()
                    .and_then(|source| self.viewer_order.slot_of(source))
            })
            .flatten();
        self.viewer.stop_scroll();
        self.organizer.clamp(self.viewer.page_count());

        if mode != self.view_mode && mode == ViewMode::Organizer {
            self.cancel_sidebar_resize();
            native_window::set_grabbing_cursor(false);
            self.reader_sidebar_open = self.sidebar.open;
            self.sidebar.open = false;
            self.sidebar_animating = false;
            self.motion.set_sidebar(false);
            if self.annotation.suspend_for_organizer() {
                self.motion.set_annotation(false);
            }
        } else if mode != self.view_mode {
            self.organizer_animating = false;
            if self.reader_sidebar_open && !self.sidebar.open {
                self.sidebar.open = true;
                self.motion.set_sidebar(true);
            }
            if self.annotation.restore_from_organizer() {
                self.motion.set_annotation(true);
            }
        }

        self.view_mode = mode;
        if let Some(double_page) = double_page {
            self.viewer.set_double_page(double_page);
        }
        let size = self.window_size;
        let top_layout = self.top_chrome_layout_at(size.width);
        match mode {
            ViewMode::Reader => self.viewer.set_viewport(if self.immersive {
                size
            } else {
                self.page_view_size_at(size)
            }),
            ViewMode::Organizer => self.organizer.set_size(
                Size::new(
                    size.width,
                    (size.height
                        - if self.immersive {
                            0.0
                        } else {
                            top_layout.content_top
                        })
                    .max(0.0),
                ),
                self.viewer.page_count(),
                &self.order,
            ),
        }
        if let Some(page) = focus {
            self.navigate(navigation::Request {
                destination: navigation::Destination::LoadedSlot { page, top: None },
                effect: navigation::Effect::Immediate,
                record: false,
            });
        }
        if mode == ViewMode::Organizer
            && let Some(source) = self.organizer.focused()
        {
            self.organizer
                .reveal_source(source, self.viewer.page_count(), &self.order);
        }
        if transition.is_some() {
            self.motion.view = Tween::new(1.0);
        } else {
            self.motion.switch_view();
        }
        self.view_transition = transition;
    }

    /// Tells the engine what the current view is missing. Called after
    /// anything that changes what is on screen.
    fn settle_edit_animation(&mut self, sidebar_pages: &[u32], content_ready: bool) {
        let Some(animation) = &self.edit_animation else {
            return;
        };
        let now = Instant::now();
        if animation.is_active(now) {
            return;
        }
        if animation.kind == EditKind::Delete {
            self.edit_animation = None;
            return;
        }

        let main_pages: Vec<u32> = match self.view_mode {
            ViewMode::Reader => self.viewer.visible_pages().collect(),
            ViewMode::Organizer => self.organizer.wanted_pages(
                self.viewer.page_count(),
                &self.order,
                &self.viewer_order,
            ),
        };
        let visible = animation.pages.iter().any(|page| {
            page.to_slot
                .is_some_and(|slot| main_pages.contains(&slot) || sidebar_pages.contains(&slot))
        });
        if !visible || content_ready {
            self.edit_animation = None;
        }
    }

    fn sync(&mut self) {
        let mut sidebar_pages = sidebar_thumbnails(&self.sidebar, &self.order, &self.viewer_order);
        if let Some(transition) = &self.view_transition {
            sidebar_pages.extend(
                transition
                    .sources()
                    .filter_map(|source| self.viewer_order.slot_of(source)),
            );
            sidebar_pages.sort_unstable();
            sidebar_pages.dedup();
        }
        let wanted = match self.view_mode {
            ViewMode::Reader => reader_wanted(&mut self.viewer, &sidebar_pages),
            ViewMode::Organizer => {
                let mut pages = self.organizer.wanted_pages(
                    self.viewer.page_count(),
                    &self.order,
                    &self.viewer_order,
                );
                pages.extend(sidebar_pages.iter().copied());
                pages.sort_unstable();
                pages.dedup();
                self.viewer.wanted_thumbnails(&pages)
            }
        };

        self.settle_edit_animation(
            &sidebar_pages,
            wanted.tiles.is_empty() && wanted.thumbnails.is_empty(),
        );

        if self.view_mode == ViewMode::Reader
            && self.document().is_some()
            && self.viewer.has_viewport()
            && self.viewer.is_complete()
        {
            trace::mark("view complete");
        }

        if self.view_mode == ViewMode::Reader
            && let Some(test) = self.scroll_test.as_mut()
        {
            test.missing = !self.viewer.is_complete();
        }

        let has_view = match self.view_mode {
            ViewMode::Reader => self.viewer.has_viewport(),
            ViewMode::Organizer => self.organizer.size != Size::ZERO,
        };
        let settled = self.opening.is_none()
            && !self.find.searching
            && has_view
            && wanted.tiles.is_empty()
            && wanted.texts.is_empty()
            && wanted.thumbnails.is_empty();

        if settled && self.screenshot_countdown.is_none() && self.options.screenshot.is_some() {
            self.screenshot_countdown = Some(2);
        }

        if settled
            && self.document().is_some()
            && self.view_mode == ViewMode::Reader
            && self.scroll_test.is_none()
            && self.options.scroll_test.is_some()
        {
            trace::memory("before scrolling");
            self.scroll_test = Some(ScrollTest {
                last: Instant::now(),
                intervals: Vec::new(),
                missing: false,
                incomplete: 0,
            });
        }

        let page = match self.view_mode {
            ViewMode::Reader => self.current_page(),
            ViewMode::Organizer => self
                .organizer
                .focused()
                .and_then(|source| self.viewer_slot(source))
                .unwrap_or_else(|| self.current_page()),
        };

        if let Some(doc) = self.document().cloned() {
            let changed = self
                .last_wanted
                .as_ref()
                .is_none_or(|(last_doc, last)| *last_doc != doc.id || last != &wanted);
            if changed {
                let last = engine::Wanted {
                    received: wanted.received,
                    tiles: wanted.tiles.clone(),
                    texts: wanted.texts.clone(),
                    thumbnails: wanted.thumbnails.clone(),
                };
                self.engine.want(doc.id, wanted);
                self.last_wanted = Some((doc.id, last));
            }
            self.sidebar.follow(Some(&doc), page);
        } else {
            self.last_wanted = None;
        }
    }

    /// Searches the document for the find bar's query, from where the reader
    /// is. A blank query only clears the last search.
    fn search(&mut self) {
        let from = self.viewer.begin_search();

        self.find.id += 1;
        self.find.searching = !self.find.query.trim().is_empty();
        self.find.capped = false;
        trace::note(|| format!("search for {:?}", self.find.query));
        self.engine
            .search(self.find.id, self.find.query.clone(), from);
    }

    fn open_find(&mut self) -> Task<Message> {
        if self.document().is_none() {
            return Task::none();
        }

        // Reopening brings the last query's matches back.
        if !self.find.open {
            self.find.open = true;
            self.motion.set_find(true);
            self.search();
        }

        Task::batch([
            iced::widget::operation::focus(Find::FIELD),
            iced::widget::operation::select_all(Find::FIELD),
        ])
    }

    fn close_find(&mut self) -> Task<Message> {
        self.find.open = false;
        self.motion.set_find(false);
        self.find.id += 1;
        self.find.searching = false;
        self.engine.search(self.find.id, String::new(), 0);
        self.viewer.clear_matches();

        // Hand the keyboard back to the document: focusing an id nothing
        // carries takes focus away from the field.
        iced::widget::operation::focus(iced::widget::Id::new("document"))
    }

    fn refresh_page_input(&mut self) {
        self.page_input = if self.document().is_some() {
            (self.current_page() + 1).to_string()
        } else {
            String::new()
        };
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        if matches!(message, Message::Animate(_)) {
            if self.pending.load(Ordering::Acquire) {
                let produced = self.drain();
                let task = self.handle(message);
                return Task::batch([produced, task]);
            }
            return self.handle(message);
        }

        let page_before = self.current_page();
        let produced = self.drain();
        let task = self.handle(message);

        self.sync();

        let page = self.current_page();

        if page != page_before {
            self.refresh_page_input();
            self.sidebar
                .reveal_source(self.viewer_source(page), &self.order, &self.viewer_order);
        }

        let menu_sync = self.sync_menu_task();
        Task::batch([produced, task, menu_sync])
    }

    fn menu_state(&self) -> macos_menu::MenuState {
        let has_document = self.viewer.document().is_some() && self.opening.is_none();
        let has_target = match self.view_mode {
            ViewMode::Reader => has_document,
            ViewMode::Organizer => has_document && !self.organizer.selected.is_empty(),
        };
        macos_menu::MenuState {
            language: self.language,
            has_document,
            busy: self.document_busy(),
            dirty: self.is_dirty(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
            can_extract: has_target,
            can_delete: has_target && self.can_delete(),
            can_find_step: self.find.open && self.viewer.match_count() > 0,
            sidebar_open: self.sidebar.open,
            view_mode: self.view_mode,
            double_page: self.viewer.is_double_page(),
            can_back: self.can_navigate_back(),
            can_forward: self.can_navigate_forward(),
            immersive: self.immersive,
            presenting: self.presenting(),
            dialog_open: self.dialog.is_some(),
            can_merge_windows: !cfg!(test) && crate::instance::has_other_live_windows(),
            recent_files: self.recent_files.clone(),
        }
    }

    fn sync_menu_task(&mut self) -> Task<Message> {
        if !cfg!(target_os = "macos") || cfg!(test) {
            return Task::none();
        }
        let state = self.menu_state();
        if self.last_menu_state.as_ref() == Some(&state) {
            return Task::none();
        }
        self.last_menu_state = Some(state.clone());
        window::oldest()
            .and_then(move |id| {
                let state = state.clone();
                window::run(id, move |_| macos_menu::sync(state))
            })
            .discard()
    }

    fn handle_menu_command(&mut self, command: macos_menu::MenuCommand) -> Task<Message> {
        use macos_menu::MenuCommand;

        match command {
            MenuCommand::About => self.handle(Message::ShowAbout),
            MenuCommand::Settings => self.handle(Message::ShowSettings),
            MenuCommand::Quit => self.handle(Message::WindowAction(WindowAction::Close)),
            MenuCommand::Open => self.handle(Message::OpenDialog),
            MenuCommand::OpenRecent(index) => {
                if let Some(path) = self.recent_files.get(index).cloned() {
                    self.handle(Message::OpenRecent(path))
                } else {
                    Task::none()
                }
            }
            MenuCommand::ClearRecent => self.handle(Message::ClearRecentFiles),
            MenuCommand::Save => self.handle(Message::Save),
            MenuCommand::SaveAs => self.handle(Message::SaveAs),
            MenuCommand::CloseDocument => self.handle(Message::CloseDocument),
            MenuCommand::Export => self.handle(Message::Export),
            MenuCommand::Compact => self.handle(Message::Compact),
            MenuCommand::Print => self.handle(Message::Print),
            MenuCommand::Undo => self.handle(Message::Undo),
            MenuCommand::Redo => self.handle(Message::Redo),
            MenuCommand::Find => self.handle(Message::Find),
            MenuCommand::FindNext => self.handle(Message::FindStep(1)),
            MenuCommand::FindPrev => self.handle(Message::FindStep(-1)),
            MenuCommand::RotateLeft => self.handle(Message::Rotate(-1)),
            MenuCommand::RotateRight => self.handle(Message::Rotate(1)),
            MenuCommand::Extract => self.handle(Message::Extract),
            MenuCommand::DeletePages => self.handle(Message::DeletePages),
            MenuCommand::ToggleSidebar => self.handle(Message::ToggleSidebar),
            MenuCommand::SinglePage => self.handle(Message::SetReadingLayout(false)),
            MenuCommand::DoublePage => self.handle(Message::SetReadingLayout(true)),
            MenuCommand::Organizer => self.handle(Message::SetView(ViewMode::Organizer)),
            MenuCommand::ZoomIn => {
                if self.view_mode == ViewMode::Reader && self.viewer.document().is_some() {
                    self.viewer.zoom_step(1);
                }
                Task::none()
            }
            MenuCommand::ZoomOut => {
                if self.view_mode == ViewMode::Reader && self.viewer.document().is_some() {
                    self.viewer.zoom_step(-1);
                }
                Task::none()
            }
            MenuCommand::ZoomReset => self.handle(Message::ZoomReset),
            MenuCommand::FitWidth => self.handle(Message::Fit(Fit::Width)),
            MenuCommand::FitPage => self.handle(Message::Fit(Fit::Page)),
            MenuCommand::NavigateBack => self.handle(Message::NavigateBack),
            MenuCommand::NavigateForward => self.handle(Message::NavigateForward),
            MenuCommand::ToggleImmersive => self.handle(Message::ToggleImmersive),
            MenuCommand::StartPresentation => self.start_presentation(false),
            MenuCommand::MergeAllWindows => self.handle(Message::MergeAllWindows),
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if self.presenting()
            && matches!(
                &message,
                Message::ToggleImmersive
                    | Message::SetReadingLayout(_)
                    | Message::SetView(_)
                    | Message::Annotation(_)
            )
        {
            return Task::none();
        }
        if matches!(
            message,
            Message::Save | Message::SaveAs | Message::WindowAction(WindowAction::Close)
        ) {
            self.close_more_menu();
        }
        if matches!(
            &message,
            Message::Viewer(
                Interaction::Scrolled { .. }
                    | Interaction::Panned { .. }
                    | Interaction::Zoomed { .. }
                    | Interaction::Pressed { .. }
                    | Interaction::Dragged { .. }
                    | Interaction::ScrolledTo { .. }
            ) | Message::OrganizerScrolled(_)
                | Message::OrganizerScrolledTo(_)
                | Message::OrganizerClicked { .. }
                | Message::ZoomTo(_)
                | Message::Fit(_)
                | Message::Rotate(_)
                | Message::DeletePages
        ) {
            self.view_transition = None;
        }
        match message {
            // Every update takes in what the engine has produced.
            Message::Engine => {}
            Message::Animate(now) => {
                if let Some(transition) = &mut self.view_transition
                    && !transition.advance(now)
                {
                    self.view_transition = None;
                }
                if self.organizer.scrolling() {
                    self.organizer.advance_scroll(now);
                    self.sync();
                }
                if self.sidebar.scrolling() {
                    self.sidebar.advance_scroll(now);
                    self.sync();
                }
                if self.viewer.scrolling() {
                    self.viewer.advance_scroll(now);
                    self.sync();
                    self.refresh_page_input();
                    self.sync_active_tab_slot();
                    self.sync_instance_documents();
                }
                self.motion.advance(now);
                self.dialog_motion.advance(now);
                self.presentation_fade.advance(now);
                if self.dialog_motion.value <= 0.001 && self.dialog_motion.to == 0.0 {
                    self.dialog = None;
                }
                self.toolbar_hover_amount.advance(now);
                self.advance_tab_animations(now);
                if let Some(animation) = &mut self.edit_animation {
                    animation.advance(now);
                }
                if !self.motion.is_active(now)
                    && !self.toolbar_hover_amount.is_active(now)
                    && self
                        .edit_animation
                        .as_ref()
                        .is_none_or(|animation| !animation.is_active(now))
                {
                    self.sync();
                }
                return self.sidebar.outline_scroll_task();
            }
            Message::ToolbarHover { control, hovered } => {
                if hovered {
                    if self.toolbar_hover_control != Some(control) {
                        self.toolbar_hover_control = Some(control);
                        self.toolbar_hover_amount = Tween::new(0.0);
                    }
                    self.toolbar_hover_amount
                        .retarget(1.0, TOOLBAR_HOVER_DURATION);
                } else if self.toolbar_hover_control == Some(control) {
                    self.toolbar_hover_amount
                        .retarget(0.0, TOOLBAR_HOVER_DURATION);
                }
            }
            Message::ExternalActivate(command) => {
                let _ = self.focus_open_document(&command.document);
            }
            Message::MenuCommand(command) => return self.handle_menu_command(command),
            Message::Viewer(interaction) => match interaction {
                Interaction::Resized(size) => {
                    // Published while the first frame was being drawn.
                    trace::mark("first frame drawn");
                    self.viewer.set_viewport(size);
                }
                Interaction::PresentationStep(direction) => {
                    let _ = self.presentation_step(direction);
                }
                Interaction::Scrolled { dx, dy } => self.viewer.wheel_by(dx, dy),
                Interaction::Panned { dx, dy } => {
                    self.viewer.scroll_by(dx, dy);
                    if dx == 0.0 && dy == 0.0 {
                        return native_window::apply_grabbing_cursor_task();
                    }
                }
                Interaction::Zoomed { factor, at } => self.viewer.zoom_by(factor, Some(at)),
                Interaction::Pressed {
                    at,
                    granularity,
                    extend,
                } => {
                    if !self.presenting() && self.annotation.mode_open {
                        // VectorCraft `text.rs`: clicking outside while inline text editing is
                        // active commits and exits edit mode without immediately creating another
                        // text box or triggering a PDF link on that same click.
                        if self.annotation.is_text_editing() {
                            if self.annotation.commit_text_edit() {
                                self.record_annotation_undo();
                            }
                            self.annotation_consumed_press = true;
                            return iced::widget::operation::focus(iced::widget::Id::new(
                                "document",
                            ));
                        }

                        let temp_select = self.modifiers.command();
                        let effective_tool = self.annotation.effective_tool(temp_select);
                        if effective_tool == ToolId::Highlight {
                            if self.viewer.page_at_screen(at).is_some() {
                                let initial = self.text_highlight_pages(at, at, granularity);
                                self.annotation
                                    .begin_text_highlight(at, granularity, initial);
                                self.annotation_consumed_press = true;
                                self.viewer.clear_selection();
                            } else {
                                self.annotation_consumed_press = false;
                                self.annotation.clear_selection();
                            }
                        } else if let Some(hit) = self.annotation_page_hit(at) {
                            let double_click = granularity == crate::engine::Granularity::Word;
                            let outcome = self.annotation.pointer_down_with_select(
                                hit,
                                double_click,
                                temp_select,
                            );
                            if outcome.recorded_edit {
                                self.record_annotation_undo();
                            }
                            if outcome.consumed {
                                self.annotation_consumed_press = true;
                                self.viewer.clear_selection();
                                if outcome.focus_text_input {
                                    return iced::widget::operation::focus(
                                        AnnotationState::TEXT_FIELD,
                                    );
                                }
                            } else {
                                self.annotation_consumed_press = false;
                                self.annotation.clear_selection();
                                self.viewer.press(at, granularity, extend);
                            }
                        } else {
                            self.annotation_consumed_press = false;
                            self.annotation.clear_selection();
                            self.viewer.press(at, granularity, extend);
                        }
                    } else {
                        self.annotation_consumed_press = false;
                        self.viewer.press(at, granularity, extend);
                    }
                }
                Interaction::Dragged { at } => {
                    if let Some((start, granularity)) = self.annotation.text_highlight_drag() {
                        let pages = self.text_highlight_pages(start, at, granularity);
                        self.annotation.update_text_highlight(pages);
                    } else if self.annotation.is_dragging() {
                        if let Some(source) = self.annotation.dragging_source()
                            && let Some(tf) = self.annotation_page_transform(source)
                        {
                            let mods = PointerMods {
                                shift: self.modifiers.shift(),
                                alt: self.modifiers.alt(),
                                space: self.annotation_space_held,
                            };
                            let target = self
                                .viewer
                                .page_at_screen(at)
                                .or_else(|| {
                                    self.annotation
                                        .move_preview_center_screen(at, tf, mods.shift)
                                        .and_then(|center| self.viewer.page_at_screen(center))
                                })
                                .map(|(slot, rect, page_size)| {
                                    let target_source = self.viewer_order.source_at(slot);
                                    let rotation = self.edits.current().rotation_of(target_source);
                                    (
                                        target_source,
                                        PageTransform::new(rect, rotation),
                                        Size::new(page_size.width, page_size.height),
                                    )
                                });
                            self.annotation
                                .pointer_drag_with_target(at, tf, target, mods);
                        }
                    } else {
                        self.viewer.drag(at);
                    }
                }
                Interaction::Released => {
                    if self.annotation.is_dragging() {
                        let outcome = self.annotation.pointer_up();
                        self.annotation_space_held = false;
                        if outcome.recorded_edit {
                            self.record_annotation_undo();
                        }
                        if outcome.focus_text_input {
                            return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                        }
                    }
                }
                Interaction::Clicked { at } => {
                    if self.annotation_consumed_press {
                        self.annotation_consumed_press = false;
                    } else if let Some(target) =
                        self.viewer.link_at(at).map(|link| link.target.clone())
                    {
                        self.follow(target);
                    }
                }
                Interaction::ScrolledTo { fraction } => self.viewer.scroll_to_fraction(fraction),
            },
            Message::Annotation(annotation_message) => {
                if matches!(annotation_message, AnnotationMessage::ToggleMode)
                    && (self.view_mode != ViewMode::Reader || self.viewer.document().is_none())
                {
                    return Task::none();
                }
                let effect = self.annotation.update(annotation_message);
                if effect.recorded_edit {
                    self.record_annotation_undo();
                }
                if effect.mode_changed {
                    if !self.annotation.mode_open {
                        self.annotation_space_held = false;
                    }
                    self.motion.set_annotation(self.annotation.mode_open);
                }
                if effect.focus_text_input {
                    return iced::widget::operation::focus(AnnotationState::TEXT_FIELD);
                }
                if effect.focus_document {
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                }
            }
            Message::ToggleImmersive => {
                if self.dialog.is_none() {
                    self.cancel_sidebar_resize();
                    self.view_transition = None;
                    self.immersive = !self.immersive;
                    self.toolbar_hover_control = None;
                    self.toolbar_hover_amount = Tween::new(0.0);
                    self.close_more_menu();
                    self.notify(
                        if self.immersive {
                            self.language.pick(
                                "已进入沉浸模式 · 按 Tab 恢复工具栏",
                                "Immersive mode on · Press Tab to show toolbars",
                            )
                        } else {
                            self.language.pick(
                                "已退出沉浸模式 · 按 Tab 隐藏工具栏",
                                "Immersive mode off · Press Tab to hide toolbars",
                            )
                        },
                        Tone::Info,
                    );
                }
            }
            Message::PresentationMouseMoved => self.presentation_mouse_moved(),
            Message::SetReadingLayout(double_page) => {
                self.change_view(ViewMode::Reader, Some(double_page));
            }
            Message::SetView(mode) => {
                if mode == ViewMode::Organizer {
                    let source = self.current_source();
                    self.organizer
                        .select(source, keyboard::Modifiers::default(), &self.order);
                    self.organizer
                        .reveal_source(source, self.viewer.page_count(), &self.order);
                }
                self.set_view(mode);
            }
            Message::OrganizerFrame {
                size,
                bounds,
                animating,
            } => {
                self.organizer.drop_bounds = bounds;
                self.organizer_animating = animating;
                self.organizer
                    .set_size(size, self.viewer.page_count(), &self.order);
            }
            Message::OrganizerScrolled(delta) => {
                self.organizer.wheel_by(delta, self.viewer.page_count());
            }
            Message::OrganizerScrolledTo(offset) => {
                self.organizer.scroll_to(offset, self.viewer.page_count());
            }
            Message::OrganizerClicked {
                slot,
                modifiers,
                double_click,
            } => {
                let source = self.order.source_at(slot);
                if double_click {
                    self.set_view(ViewMode::Reader);
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::Source(source),
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                } else {
                    self.organizer.select(source, modifiers, &self.order);
                    self.organizer
                        .reveal_source(source, self.viewer.page_count(), &self.order);
                }
            }
            Message::OrganizerDrag {
                source,
                slot,
                scroll,
                commit,
            } => {
                if !self.document_busy() {
                    self.order.move_source(source, slot);
                }
                self.organizer.scroll_by(scroll, self.viewer.page_count());
                if commit {
                    let mut next = self.edits.current().clone();
                    next.order.move_source(source, slot);
                    self.commit_edit(next);
                }
            }
            Message::SidebarPagesFrame {
                size,
                bounds,
                animating,
            } => {
                self.sidebar.drop_bounds = bounds;
                self.sidebar_animating = animating;
                self.sidebar.set_pages_size(
                    size,
                    self.viewer.page_count(),
                    &self.order,
                    &self.viewer_order,
                );
            }
            Message::SidebarPageClicked { source } => {
                self.jump(navigation::Destination::Source(source));
            }
            Message::SidebarPageDrag {
                source,
                slot,
                scroll,
                commit,
            } => {
                if !self.document_busy() {
                    self.order.move_source(source, slot);
                }
                self.sidebar
                    .scroll_by(scroll, &self.order, &self.viewer_order);
                if commit {
                    let mut next = self.edits.current().clone();
                    next.order.move_source(source, slot);
                    self.commit_edit(next);
                }
            }
            Message::SidebarStopWheel => self.sidebar.stop_scroll(),
            Message::SidebarResize(resize) => match resize {
                sidebar::Resize::Begin => {
                    if !self.immersive && self.sidebar.open {
                        self.view_transition = None;
                        self.sidebar_resize_origin = Some(self.sidebar.width);
                    }
                }
                sidebar::Resize::Preview(requested) => {
                    if !self.immersive && self.sidebar.open {
                        if self.sidebar_resize_origin.is_none() {
                            self.sidebar_resize_origin = Some(self.sidebar.width);
                        }
                        self.view_transition = None;
                        self.sidebar.width = self.normalize_sidebar_width(requested);
                        self.sync_reader_viewport();
                    }
                }
                sidebar::Resize::Commit(requested) => {
                    self.sidebar_resize_origin = None;
                    if !self.immersive && self.sidebar.open {
                        self.view_transition = None;
                        self.sidebar.width = self.normalize_sidebar_width(requested);
                        self.sync_reader_viewport();
                        self.persist_sidebar_width();
                    }
                }
                sidebar::Resize::Cancel => {
                    self.cancel_sidebar_resize();
                }
                sidebar::Resize::Reset => {
                    self.sidebar_resize_origin = None;
                    if self.sidebar.width.take().is_some() {
                        self.view_transition = None;
                        self.sync_reader_viewport();
                        self.persist_sidebar_width();
                    }
                }
            },
            Message::SidebarWheel(delta) => {
                self.sidebar
                    .wheel_by(delta, &self.order, &self.viewer_order);
            }
            Message::SidebarPagesScrolled(delta) => {
                self.sidebar
                    .scroll_by(delta, &self.order, &self.viewer_order);
            }
            Message::GridSize(track) => {
                self.organizer.track = track.clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                self.organizer.clamp(self.viewer.page_count());

                if let Some(page) = self.organizer.focused() {
                    self.organizer
                        .reveal_source(page, self.viewer.page_count(), &self.order);
                }
            }
            Message::DragWindow => {
                return window::oldest().and_then(window::drag::<Message>).discard();
            }
            Message::WindowSize(size) => {
                self.reset_presentation_cursor();
                if size != self.window_size {
                    self.view_transition = None;
                }
                self.window_size = size;
                let revision = self.next_window_state_revision();
                let focus_task = if std::mem::take(&mut self.bring_to_front_on_ready) {
                    native_window::activate_foreground_task()
                } else {
                    Task::none()
                };
                return Task::batch([
                    self.shape_or_prepare_window_task(),
                    maximized_state_task(revision),
                    focus_task,
                ]);
            }
            Message::WindowMaximized {
                revision,
                maximized,
            } => {
                if revision == self.window_state_revision {
                    self.window_maximized = maximized;
                }
            }
            Message::WindowAction(action) => {
                return match action {
                    WindowAction::Minimize => window::oldest()
                        .and_then(|id| window::minimize::<Message>(id, true))
                        .discard(),
                    WindowAction::Maximize => window::oldest()
                        .and_then(window::toggle_maximize::<Message>)
                        .discard(),
                    WindowAction::Close => self.request_leave(LeaveAction::Close),
                };
            }
            Message::OpenDialog => {
                self.close_more_menu();
                if self.document_busy() {
                    return Task::none();
                }
                let lang = self.language;
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title(lang.pick("打开 PDF 或图片", "Open PDF or image"))
                            .add_filter(
                                lang.pick("支持的文档", "Supported documents"),
                                &[&["pdf"][..], crate::formats::IMAGES].concat(),
                            )
                            .add_filter(lang.pick("图片", "Images"), crate::formats::IMAGES)
                            .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"])
                            .add_filter(lang.pick("所有文件", "All Files"), &["*"])
                            .pick_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    Message::Open,
                );
            }
            Message::Open(path) => {
                if let Some(path) = path {
                    return self.request_open(path);
                }
            }
            Message::ToggleSidebar => {
                self.cancel_sidebar_resize();
                self.sidebar.open = !self.sidebar.open;
                self.motion.set_sidebar(self.sidebar.open);
            }
            Message::ShowTab(tab) => {
                self.sidebar.show(tab);
                if tab != sidebar::Tab::Pages {
                    self.sidebar_animating = false;
                }
                if let Some(source) = self.focus_source() {
                    self.sidebar
                        .reveal_source(source, &self.order, &self.viewer_order);
                }
            }
            Message::ToggleOutline(index) => {
                let doc = self.document().cloned();
                self.sidebar.toggle(doc.as_deref(), index);
            }
            Message::GoTo(page) => {
                self.jump(navigation::Destination::LoadedSlot { page, top: None });
            }
            Message::NavigateBack => {
                if self.dialog.is_none()
                    && !self.presenting()
                    && self.view_mode == ViewMode::Reader
                    && self.document().is_some()
                {
                    self.navigate_back();
                }
            }
            Message::NavigateForward => {
                if self.dialog.is_none()
                    && !self.presenting()
                    && self.view_mode == ViewMode::Reader
                    && self.document().is_some()
                {
                    self.navigate_forward();
                }
            }
            Message::SidebarScrolled(viewport) => {
                if !self.sidebar.scrolling() {
                    self.sidebar.offset = viewport.absolute_offset().y;
                }
                self.sidebar.height = viewport.bounds().height;
            }
            Message::PageInput(value) => {
                self.page_input = value.chars().filter(char::is_ascii_digit).take(7).collect();
            }
            Message::PageSubmit => {
                if let Ok(page) = self.page_input.parse::<u32>() {
                    self.jump(navigation::Destination::LoadedSlot {
                        page: page.saturating_sub(1),
                        top: None,
                    });
                }
                self.refresh_page_input();
                self.sync_active_tab_slot();
                self.sync_instance_documents();

                // Hand the keyboard back to the document, as closing the
                // find bar does.
                return iced::widget::operation::focus(iced::widget::Id::new("document"));
            }
            Message::ZoomTo(zoom) => {
                if self.view_mode == ViewMode::Reader {
                    self.viewer.zoom_to(zoom, None);
                }
            }
            Message::ZoomReset => self.viewer.zoom_to(1.0, None),
            Message::Fit(fit) => {
                // Single-page fit buttons also reset an overscrolled canvas.
                let fit = if self.viewer.fit() == fit && !self.viewer.single_page_canvas() {
                    Fit::Manual
                } else {
                    fit
                };
                self.viewer.set_fit(fit);
            }
            Message::Undo => self.perform_undo(),
            Message::Redo => self.perform_redo(),
            Message::Rotate(quarter_turns) => {
                let targets = self.target_slots();
                if targets.is_empty() {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.rotate_slots(
                    &targets,
                    if quarter_turns < 0 {
                        3
                    } else {
                        quarter_turns as u8
                    },
                );
                self.commit_edit(next);
            }
            Message::DeletePages => {
                let targets = self.target_slots();
                if !self.can_delete() {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.delete_slots(&targets);
                self.commit_edit(next);
            }
            Message::Extract => {
                self.close_more_menu();
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                let pages = self.target_slots();
                if pages.is_empty() || self.document_busy() {
                    return Task::none();
                }
                let stem = doc
                    .path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "document".into());
                let name = if pages.len() == 1 {
                    format!("{stem}-page-{}.pdf", pages[0] + 1)
                } else {
                    format!("{stem}-extracted.pdf")
                };
                let directory = doc.path.parent().map(PathBuf::from);
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                let lang = self.language;

                return Task::perform(
                    async move {
                        let mut dialog = rfd::AsyncFileDialog::new()
                            .set_title(lang.pick("提取页面", "Extract Pages"))
                            .set_file_name(name)
                            .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"]);
                        if let Some(directory) = directory {
                            dialog = dialog.set_directory(directory);
                        }
                        dialog
                            .save_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    move |path| Message::ExtractTo {
                        doc: doc.id,
                        serial,
                        path,
                        pages,
                    },
                );
            }
            Message::ExtractTo {
                doc,
                serial,
                path,
                pages,
            } => {
                if let Some(path) = path {
                    if self.document().is_none_or(|current| current.id != doc)
                        || self.dialog_serial != serial
                        || self.document_busy()
                    {
                        return Task::none();
                    }
                    self.close_more_menu();
                    self.toast = Some(Toast {
                        text: self
                            .language
                            .pick("正在提取页面…", "Extracting pages…")
                            .into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: Some(0.0),
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self.engine.extract_with_annotations(
                        path.clone(),
                        pages,
                        Some(annotations),
                    );
                    self.pending_job = Some(PendingJob {
                        request,
                        doc,
                        kind: JobKind::Extract,
                        path,
                    });
                }
            }
            Message::Save => {
                self.close_more_menu();
                let Some(doc) = self.document().cloned() else {
                    self.notify(
                        self.language
                            .pick("请先打开 PDF 再保存。", "Open a PDF before saving."),
                        Tone::Error,
                    );
                    return Task::none();
                };
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                if self.annotation.commit_text_edit() {
                    self.record_annotation_undo();
                }
                if crate::formats::is_image(&doc.path) {
                    return if self.is_dirty() {
                        self.handle(Message::SaveAs)
                    } else {
                        Task::none()
                    };
                }
                if !self.is_dirty() {
                    self.notify(
                        self.language.pick("没有未保存的更改", "No unsaved changes"),
                        Tone::Info,
                    );
                    return Task::none();
                }
                self.close_more_menu();
                self.toast = Some(Toast {
                    text: self.language.pick("正在保存 PDF…", "Saving PDF…").into(),
                    tone: Tone::Info,
                    expires: None,
                    progress: None,
                });
                let annotations = self.annotation_export_snapshot();
                let request = self
                    .engine
                    .save_with_annotations(doc.path.clone(), Some(annotations));
                self.pending_job = Some(PendingJob {
                    request,
                    doc: doc.id,
                    kind: JobKind::Save,
                    path: doc.path.clone(),
                });
            }
            Message::CloseDocument => {
                self.close_more_menu();
                if self.document().is_none() {
                    return Task::none();
                }
                return self.request_leave(LeaveAction::CloseDocument);
            }
            Message::SaveAs => {
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                self.close_more_menu();
                let suggested = if crate::formats::is_image(&doc.path) {
                    doc.path.with_extension("pdf")
                } else {
                    doc.path.clone()
                };
                let name = suggested
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "document.pdf".into());
                let directory = doc.path.parent().map(PathBuf::from);
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                let lang = self.language;

                return Task::perform(
                    async move {
                        let mut dialog = rfd::AsyncFileDialog::new()
                            .set_title(lang.pick("PDF 另存为", "Save PDF As"))
                            .set_file_name(name)
                            .add_filter(lang.pick("PDF 文档", "PDF Document"), &["pdf"]);
                        if let Some(directory) = directory {
                            dialog = dialog.set_directory(directory);
                        }
                        dialog
                            .save_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    move |path| Message::SaveTo {
                        doc: doc.id,
                        serial,
                        path,
                    },
                );
            }
            Message::SaveTo { doc, serial, path } => {
                if path.is_none()
                    && self.dialog_serial == serial
                    && self.document().is_some_and(|d| d.id == doc)
                    && self.leave_after_save
                {
                    self.leave_after_save = false;
                    self.leave_action = None;
                }
                if let Some(path) = path {
                    if self.document().is_none_or(|current| current.id != doc)
                        || self.dialog_serial != serial
                        || self.document_busy()
                        || self.opening.is_some()
                    {
                        return Task::none();
                    }
                    self.close_more_menu();
                    self.toast = Some(Toast {
                        text: self.language.pick("正在保存 PDF…", "Saving PDF…").into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: None,
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self
                        .engine
                        .save_with_annotations(path.clone(), Some(annotations));
                    self.pending_job = Some(PendingJob {
                        request,
                        doc,
                        kind: JobKind::Save,
                        path,
                    });
                }
            }
            Message::Compact => self.show_dialog(dialog::Kind::Compress),
            Message::LeaveChoice(choice) => {
                if self.document_busy() || self.leave_action.is_none() {
                    return Task::none();
                }
                self.dialog_motion.retarget(0.0, Duration::from_millis(160));
                match choice {
                    LeaveChoice::Discard => {
                        let action = self.leave_action.take().unwrap();
                        return self.finish_leave(action);
                    }
                    LeaveChoice::Save => {
                        if !self.is_dirty() {
                            let action = self.leave_action.take().unwrap();
                            return self.finish_leave(action);
                        }
                        self.leave_after_save = true;
                        return self.handle(Message::Save);
                    }
                }
            }
            Message::DialogIgnore => {}
            Message::DialogClose => self.dialog_close(),
            Message::DialogFormat(format) => self.dialog_format(format),
            Message::DialogScope(scope) => self.dialog_scope(scope),
            Message::DialogScale(scale) => self.dialog_scale(scale),
            Message::DialogImagePdf(value) => self.dialog_image_pdf(value),
            Message::DialogDpi(dpi) => self.dialog_dpi(dpi),
            Message::DialogQuality(quality) => self.dialog_quality(quality),
            Message::DialogConfirm => return self.dialog_confirm(),
            Message::DialogDestination {
                doc,
                serial,
                operation,
                pages,
                path,
            } => self.dialog_destination(doc, serial, operation, pages, path),
            Message::ToggleMore => {
                self.more_open = !self.more_open;
                self.recent_menu_open = false;
            }
            Message::SetRecentMenu(open) => {
                self.recent_menu_open = self.more_open && open;
            }
            Message::OpenRecent(path) => {
                self.close_more_menu();
                return self.request_open(path);
            }
            Message::ClearRecentFiles => {
                self.recent_files.clear();
                self.recent_menu_open = false;
                if !cfg!(test) {
                    let _ = crate::preferences::save_recent_files(&self.recent_files);
                }
            }
            Message::ShowSettings => self.show_dialog(dialog::Kind::Settings),
            Message::ShowAbout => self.show_dialog(dialog::Kind::About),
            Message::ShowHiddenOptions => self.show_dialog(dialog::Kind::HiddenOptions),
            Message::SetChromeStyle(style) => {
                if self.chrome_style == style && self.hidden.chrome == Some(style) {
                    return Task::none();
                }
                self.chrome_style = style;
                self.hidden.chrome = Some(style);
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                let top_layout = self.top_chrome_layout();
                self.sidebar.height = (self.window_size.height
                    - top_layout.sidebar_top
                    - theme::sidebar_bottom_for(self.chrome_style))
                .max(0.0)
                    - sidebar::header_height(self.chrome_style);
                let insets = self.reader_insets_at(self.window_size.width);
                self.viewer.set_viewport(Size::new(
                    (self.window_size.width - insets.left - insets.right).max(1.0),
                    (self.window_size.height - insets.top - insets.bottom).max(1.0),
                ));
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
                self.sync();
                return native_window::shape_window_task(
                    native_window::window_border_color(self.palette),
                    native_window::window_canvas_color(self.palette),
                    self.palette.is_dark,
                );
            }
            Message::SetFontRendering(rendering) => {
                if self.hidden.font_rendering == rendering {
                    return Task::none();
                }
                self.hidden.font_rendering = rendering;
                self.engine.set_lcd_text(rendering == FontRendering::Sharp);
                self.viewer.invalidate_tiles();
                self.last_wanted = None;
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
                self.sync();
            }
            Message::SetWheelBehavior(behavior) => {
                if self.hidden.wheel_behavior == behavior {
                    return Task::none();
                }
                self.hidden.wheel_behavior = behavior;
                self.viewer
                    .set_wheel_zoom_default(behavior == WheelBehavior::Zoom);
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
            }
            Message::SetAccentStyle(accent) => {
                if self.hidden.accent == accent {
                    return Task::none();
                }
                self.hidden.accent = accent;
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                if !cfg!(test) {
                    let _ = crate::preferences::save_hidden_preferences(self.hidden);
                }
            }
            Message::ToggleRemember => {
                let enabled = !self.remember_reading;
                match crate::preferences::save_remember(enabled) {
                    Ok(()) => {
                        self.remember_reading = enabled;
                        self.reading_suppressed = false;
                    }
                    Err(error) => self.notify(
                        self.language.save_remember_error(&error.to_string()),
                        Tone::Error,
                    ),
                }
            }
            Message::ToggleOpenInTabs => {
                let enabled = !self.open_in_tabs;
                if cfg!(test) {
                    self.open_in_tabs = enabled;
                } else {
                    match crate::preferences::save_open_in_tabs(enabled) {
                        Ok(()) => self.open_in_tabs = enabled,
                        Err(error) => self.notify(
                            format!(
                                "{}{error}",
                                self.language.pick(
                                    "无法保存标签页设置：",
                                    "Could not save tab preference: ",
                                )
                            ),
                            Tone::Error,
                        ),
                    }
                }
            }
            Message::WindowFocus(focused) => {
                self.window_focused = focused;
                if !cfg!(test) {
                    crate::instance::set_window_focused(focused);
                }
            }
            Message::OpenExternal(path) => {
                let open_in_tabs = if cfg!(test) {
                    self.open_in_tabs
                } else {
                    crate::preferences::load_open_in_tabs()
                };
                self.open_in_tabs = open_in_tabs;
                if let Some(existing) = self.find_tab_by_path(&path) {
                    let select = self.select_tab(existing);
                    let focus = if cfg!(test) {
                        Task::none()
                    } else {
                        window::oldest().and_then(window::gain_focus)
                    };
                    return Task::batch([select, focus]);
                }
                if !open_in_tabs && (self.document().is_some() || self.opening.is_some()) {
                    if !cfg!(test)
                        && let Err(error) = spawn_detached_window(
                            &path,
                            None,
                            self.options.chrome,
                            self.options.light,
                        )
                    {
                        self.notify(
                            format!(
                                "{}{error}",
                                self.language
                                    .pick("无法打开独立窗口：", "Could not open a new window: ")
                            ),
                            Tone::Error,
                        );
                    }
                    return Task::none();
                }
                if !self.window_focused
                    && !cfg!(test)
                    && crate::instance::try_handoff_to_focused_peer(&path)
                {
                    return Task::none();
                }
                let in_batch = self
                    .recent_drop_batch_at
                    .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
                self.recent_drop_batch_at = Some(Instant::now());
                let open_task = if self.opening.is_some() || in_batch {
                    self.open_in_background_tab(path);
                    Task::none()
                } else {
                    self.open_in_tab(path)
                };
                let focus = if cfg!(test) {
                    Task::none()
                } else {
                    window::oldest().and_then(window::gain_focus)
                };
                return Task::batch([open_task, focus]);
            }
            Message::ClearReading => {
                let empty = crate::reading::Store::default();
                if let Some(path) = &self.reading_path {
                    match empty.save(path) {
                        Ok(()) => {
                            self.reading_store = empty;
                            self.reading_suppressed = true;
                            self.notify(
                                self.language
                                    .pick("已清除阅读记录", "Reading history cleared"),
                                Tone::Info,
                            );
                        }
                        Err(error) => self.notify(
                            self.language.clear_reading_error(&error.to_string()),
                            Tone::Error,
                        ),
                    }
                }
            }
            Message::OpenProject(releases) => {
                if let Some(address) = web::Address::parse(if releases {
                    "https://github.com/kelsoz/Folio-Flow/releases"
                } else {
                    "https://github.com/kelsoz/Folio-Flow"
                }) {
                    address.open();
                }
            }
            Message::DefaultPdf => {
                return Task::perform(
                    async { crate::web::default_pdf().map_err(|e| e.to_string()) },
                    Message::DefaultPdfResult,
                );
            }
            Message::DefaultPdfResult(result) => match result {
                Ok(()) => self.notify(
                    self.language.pick(
                        "请在 Windows 设置中选择 Folio Flow 作为 PDF 默认应用",
                        "Choose Folio Flow as your default PDF app in Windows Settings",
                    ),
                    Tone::Info,
                ),
                Err(error) => self.notify(self.language.default_pdf_error(&error), Tone::Error),
            },
            Message::Export => self.show_dialog(dialog::Kind::Export),
            Message::Print => {
                if self.document_busy() || self.opening.is_some() {
                    return Task::none();
                }
                let Some(doc) = self.document().cloned() else {
                    return Task::none();
                };
                self.dialog_serial += 1;
                let serial = self.dialog_serial;
                return window::oldest()
                    .and_then(|id| window::run(id, |window| native_window::window_handle(window)))
                    .map(move |owner| Message::PrintOwner {
                        owner,
                        doc: doc.id,
                        serial,
                    });
            }
            Message::PrintOwner { owner, doc, serial } => {
                if self.document().is_none_or(|current| current.id != doc)
                    || self.dialog_serial != serial
                {
                    return Task::none();
                }
                let pages = self.viewer.page_count();
                let current = self.current_page();

                // The system dialog is modal and blocks its thread.
                let (sender, receiver) = oneshot::channel();

                std::thread::spawn(move || {
                    let _ = sender.send(print::prompt(owner, pages, current));
                });

                return Task::perform(receiver, move |target| Message::PrintTarget {
                    doc,
                    serial,
                    target: Once::new(target.unwrap_or(Ok(None))),
                });
            }
            Message::PrintTarget {
                doc,
                serial,
                target,
            } => match target.take() {
                Some(Ok(Some(target)))
                    if self.document().is_some_and(|current| current.id == doc)
                        && self.dialog_serial == serial =>
                {
                    self.toast = Some(Toast {
                        text: self.language.pick("正在打印…", "Printing…").into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: Some(0.0),
                    });
                    let annotations = self.annotation_export_snapshot();
                    let request = self
                        .engine
                        .print_with_annotations(target, Some(annotations));
                    self.pending_print = Some((request, doc));
                }
                Some(Err(error))
                    if self.document().is_some_and(|current| current.id == doc)
                        && self.dialog_serial == serial =>
                {
                    self.notify(error, Tone::Error);
                }
                _ => {}
            },
            Message::SetTheme(mode) => {
                if self.theme_mode == mode {
                    return Task::none();
                }
                self.theme_mode = mode;
                if mode == ThemeMode::System && !cfg!(test) {
                    self.system_theme_light =
                        crate::preferences::system_is_light().or(self.system_theme_light);
                }
                self.palette = resolve_palette(
                    self.theme_mode,
                    self.system_theme_light,
                    self.chrome_style,
                    self.hidden.accent,
                );
                if !cfg!(test)
                    && let Err(error) = crate::preferences::save_theme(mode)
                {
                    self.notify(
                        self.language.save_theme_error(&error.to_string()),
                        Tone::Error,
                    );
                }
                let border = native_window::shape_window_task(
                    native_window::window_border_color(self.palette),
                    native_window::window_canvas_color(self.palette),
                    self.palette.is_dark,
                );
                let query = if mode == ThemeMode::System && !cfg!(test) {
                    iced::system::theme().map(Message::SystemThemeChanged)
                } else {
                    Task::none()
                };
                return Task::batch([border, query]);
            }
            Message::SystemThemeChanged(mode) => {
                match mode {
                    iced::theme::Mode::Light => self.system_theme_light = Some(true),
                    iced::theme::Mode::Dark => self.system_theme_light = Some(false),
                    iced::theme::Mode::None => {}
                }
                if self.theme_mode == ThemeMode::System {
                    let next = resolve_palette(
                        self.theme_mode,
                        self.system_theme_light,
                        self.chrome_style,
                        self.hidden.accent,
                    );
                    if next != self.palette {
                        self.palette = next;
                        return native_window::shape_window_task(
                            native_window::window_border_color(self.palette),
                            native_window::window_canvas_color(self.palette),
                            self.palette.is_dark,
                        );
                    }
                }
            }
            Message::SetLanguage(language) => {
                if self.language != language {
                    self.language = language;
                    if !cfg!(test) {
                        crate::i18n::set_current(language);
                        if let Err(error) = crate::preferences::save_language(language) {
                            self.notify(
                                self.language.save_language_error(&error.to_string()),
                                Tone::Error,
                            );
                        }
                    }
                }
            }
            Message::Find => {
                self.set_view(ViewMode::Reader);
                return self.open_find();
            }
            Message::FindInput(query) => {
                self.find.query = query;
                self.search();
            }
            Message::FindSubmit => {
                return self.handle(Message::FindStep(step_match(&self.modifiers)));
            }
            Message::FindStep(direction) => self.viewer.step_match(direction),
            Message::Escape => {
                if self.presenting() {
                    return self.stop_presentation();
                }
                if self.dialog.is_some() {
                    return self.handle(Message::DialogClose);
                }
                if self.cancel_sidebar_resize() {
                    return Task::none();
                }
                if self.more_open {
                    self.close_more_menu();
                    return Task::none();
                } else if self.find.open {
                    return self.close_find();
                } else if self.annotation.is_text_editing() {
                    if self.annotation.commit_text_edit() {
                        self.record_annotation_undo();
                    }
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                } else if self.annotation.cancel_drag() {
                    self.annotation_space_held = false;
                    return Task::none();
                } else if self.annotation.selected().is_some() {
                    self.annotation.clear_selection();
                    return Task::none();
                } else if self.annotation.mode_open && self.annotation.active_tool != ToolId::Select
                {
                    self.annotation
                        .update(AnnotationMessage::SelectTool(ToolId::Select));
                    return Task::none();
                }

                match self.view_mode {
                    ViewMode::Reader => self.viewer.clear_selection(),
                    ViewMode::Organizer => self.organizer.clear_selection(),
                }
            }
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                return self.key_pressed(key, modifiers);
            }
            Message::Key(keyboard::Event::KeyReleased { key, .. }) => {
                if matches!(key.as_ref(), Key::Named(Named::Space)) {
                    self.annotation_space_held = false;
                }
            }
            Message::Key(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers = modifiers;
            }
            Message::FileHovered(path) => {
                if self.document_busy() || self.opening.is_some() || self.dialog.is_some() {
                    return Task::none();
                }
                self.close_more_menu();
                self.external_drop.path = Some(path);
                self.external_drop.hovering = true;
                return external_position_task(None);
            }
            Message::FileHoverLeft => {
                self.organizer.clamp(self.viewer.page_count());
                self.sidebar.clamp_pages(&self.order, &self.viewer_order);
                if !self.external_drop.importing {
                    self.external_drop = file_drop::State::default();
                }
            }
            Message::ExternalPoll => {
                if self.external_drop.hovering {
                    return external_position_task(None);
                }
            }
            Message::ExternalPosition(point) => {
                if self.external_drop.hovering {
                    self.update_drop_target(point, true);
                }
            }
            Message::FileDropped(path) => return external_position_task(Some(path)),
            Message::DropAt { path, point } => {
                if self.document_busy() || self.dialog.is_some() {
                    self.notify(
                        self.language.pick(
                            "请等待当前操作完成后再拖入文件",
                            "Please wait for the current operation to finish before dropping files",
                        ),
                        Tone::Info,
                    );
                    return Task::none();
                }
                let in_drop_batch = self
                    .recent_drop_batch_at
                    .is_some_and(|at| at.elapsed() <= DROP_BATCH_WINDOW);
                if self.opening.is_some() {
                    self.external_drop = file_drop::State::default();
                    if file_drop::supported(&path) {
                        self.recent_drop_batch_at = Some(Instant::now());
                        if !cfg!(test) && crate::instance::try_activate_existing_document(&path) {
                            return Task::none();
                        }
                        self.open_in_background_tab(path);
                    } else {
                        self.notify(
                            self.language.pick(
                                "不支持此文件格式，请打开 PDF 或常见图片",
                                "Unsupported format. Open a PDF or supported image",
                            ),
                            Tone::Info,
                        );
                    }
                    return Task::none();
                }
                if point.is_none() && self.document().is_some() {
                    self.external_drop = file_drop::State::default();
                    self.notify(
                        self.language.pick(
                            "无法确定放置位置，请重新拖入页面导航栏或页面编排视图",
                            "Could not determine drop position; drop onto the Pages sidebar or Page Organizer",
                        ),
                        Tone::Error,
                    );
                    return Task::none();
                }
                self.external_drop.path = Some(path.clone());
                self.update_drop_target(point, false);
                self.external_drop.hovering = false;
                if let Some(target) = self.external_drop.target {
                    if !file_drop::supported(&path) {
                        self.external_drop = file_drop::State::default();
                        self.notify(
                            self.language.pick(
                                "支持拖入 PDF、PNG、JPG、WebP、BMP、GIF 和 TIFF 文件",
                                "Supported drop formats: PDF, PNG, JPG, WebP, BMP, GIF, and TIFF",
                            ),
                            Tone::Error,
                        );
                        return Task::none();
                    }
                    let doc = self.document().unwrap().clone();
                    self.external_drop.importing = true;
                    let request = self.engine.import_pages(engine::ImportRequest {
                        edit: engine::EditRequest {
                            doc: doc.id,
                            sources: self.edits.current().order.as_sources().to_vec(),
                            rotations: self.edits.current().rotations().collect(),
                        },
                        path,
                        slot: target.slot,
                    });
                    self.pending_edit = Some(PendingEdit {
                        request,
                        doc: doc.id,
                        imported: true,
                        previous: self.edits.clone(),
                        animation: None,
                        focus: None,
                        selection: Vec::new(),
                    });
                    self.toast = Some(Toast {
                        text: self
                            .language
                            .pick("正在插入页面…", "Inserting pages…")
                            .into(),
                        tone: Tone::Info,
                        expires: None,
                        progress: None,
                    });
                } else {
                    self.external_drop = file_drop::State::default();
                    if file_drop::supported(&path) {
                        self.recent_drop_batch_at = Some(Instant::now());
                        if in_drop_batch {
                            if !cfg!(test) && crate::instance::try_activate_existing_document(&path)
                            {
                                return Task::none();
                            }
                            self.open_in_background_tab(path);
                            return Task::none();
                        }
                        return self.request_open(path);
                    } else {
                        self.notify(
                            self.language.pick(
                                "不支持此文件格式，请打开 PDF 或常见图片",
                                "Unsupported format. Open a PDF or supported image",
                            ),
                            Tone::Info,
                        );
                    }
                }
            }
            Message::ScaleFactor(scale_factor) => {
                self.set_scale_factor(scale_factor);
                return self.shape_or_prepare_window_task();
            }
            Message::Tick(now) => {
                if !cfg!(test) {
                    if crate::instance::take_merge_close_request() {
                        return self.request_leave(LeaveAction::Close);
                    }
                    let pending_opens = crate::instance::take_pending_open_requests();
                    if !pending_opens.is_empty() {
                        let mut tasks = Vec::new();
                        for (idx, path) in pending_opens.into_iter().enumerate() {
                            if idx == 0 && self.opening.is_none() {
                                tasks.push(self.open_in_tab(path));
                            } else {
                                self.open_in_background_tab(path);
                            }
                        }
                        tasks.push(native_window::activate_foreground_task());
                        return Task::batch(tasks);
                    }
                }

                self.presentation_cursor_tick(now);

                if self
                    .toast
                    .as_ref()
                    .and_then(|toast| toast.expires)
                    .is_some_and(|expires| now >= expires)
                {
                    self.toast = None;
                }

                if self
                    .resting_since
                    .is_some_and(|since| now.duration_since(since) >= SCROLL_TEST_REST)
                {
                    trace::memory("at rest");
                    return iced::exit();
                }

                match self.screenshot_countdown {
                    Some(0) => {
                        self.screenshot_countdown = Some(u8::MAX);
                        trace::memory("settled");
                        trace::note(|| self.viewer.cache_report());

                        return window::oldest()
                            .and_then(window::screenshot)
                            .map(|shot| Message::Screenshot(Once::new(shot)));
                    }
                    Some(u8::MAX) => {}
                    Some(frames) => self.screenshot_countdown = Some(frames - 1),
                    None => {}
                }
            }
            Message::Frame(now) => return self.scroll_test_frame(now),
            Message::DismissToast => self.toast = None,
            Message::SelectTab(index) => return self.select_tab(index),
            Message::CloseTab(index) => return self.request_close_tab(index),
            Message::StepTab(delta) => return self.step_tab(delta),
            Message::TabHover { index, hovered } => {
                if hovered {
                    self.hovered_tab = Some(index);
                } else if self.hovered_tab == Some(index) {
                    self.hovered_tab = None;
                }
            }
            Message::TabPress(index) => return self.tab_press(index),
            Message::TabDragMove(position) => self.tab_drag_move(position),
            Message::TabDragRelease => return self.tab_drag_release(),
            Message::MergeAllWindows => return self.merge_all_windows(),
            Message::Screenshot(shot) => {
                if let (Some(shot), Some(path)) = (shot.take(), self.options.screenshot.clone()) {
                    let saved = image::save_buffer(
                        &path,
                        &shot.rgba,
                        shot.size.width,
                        shot.size.height,
                        image::ColorType::Rgba8,
                    );

                    if let Err(error) = saved {
                        eprintln!("screenshot failed: {error}");
                    }
                }

                return iced::exit();
            }
        }

        Task::none()
    }

    fn engine_event(&mut self, event: engine::Event) -> Task<Message> {
        let current = self.document().map(|doc| doc.id);

        match event {
            engine::Event::Opened { request, info } => {
                if !self
                    .opening
                    .as_ref()
                    .is_some_and(|opening| opening.request == request && opening.path == info.path)
                {
                    return Task::none();
                }
                trace::mark("opened received");
                self.opening = None;
                self.annotation.clear_document();
                self.annotation_consumed_press = false;
                self.annotation_space_held = false;
                self.motion.set_annotation(false);
                let doc = info;

                if self.remember_reading
                    && let Some(path) = &self.reading_path
                {
                    self.reading_store = crate::reading::Store::load(path);
                }
                let image = crate::formats::is_image(&doc.path);
                if image {
                    let sidebar = if self.view_mode == ViewMode::Organizer {
                        self.reader_sidebar_open
                    } else {
                        self.sidebar.open
                    };
                    self.pdf_layout_before_image
                        .get_or_insert((sidebar, self.viewer.is_double_page()));
                } else {
                    self.restore_pdf_layout();
                }
                let restore = if !image
                    && self.remember_reading
                    && self.options.page.is_none()
                    && self.options.zoom.is_none()
                    && self.options.screenshot.is_none()
                {
                    self.reading_store.get(&doc.path)
                } else {
                    None
                };
                let opened_path = doc.path.clone();
                present(&mut self.viewer, &mut self.sidebar, &mut self.options, doc);
                self.record_recent(opened_path);
                self.sync_instance_documents();
                if let Some(position) = restore {
                    self.viewer.restore_reading_position(&position);
                    trace::note(|| {
                        format!(
                            "reading restored: page={}, top={}",
                            position.page + 1,
                            position.top
                        )
                    });
                }
                self.order.reset(self.viewer.page_count());
                self.edits.reset(self.viewer.page_count());
                self.viewer_order.reset(self.viewer.page_count());
                self.navigation.clear();
                self.pending_edit = None;
                self.pending_job = None;
                self.pending_print = None;
                self.edit_animation = None;
                self.close_more_menu();
                self.set_view(if self.options.organizer && !image {
                    ViewMode::Organizer
                } else {
                    ViewMode::Reader
                });
                if image {
                    self.sidebar.open = false;
                    self.reader_sidebar_open = false;
                    self.motion.set_sidebar(false);
                    self.viewer.set_fit(Fit::Page);
                    if self
                        .document()
                        .and_then(|d| d.path.extension())
                        .is_some_and(|e| {
                            e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff")
                        })
                    {
                        self.notify(
                            self.language
                                .pick("TIFF 以首页静态图打开", "Showing the first TIFF page"),
                            Tone::Info,
                        );
                    }
                }
                if self.view_mode == ViewMode::Reader {
                    // Prime `viewer.needed` before subsequent `Event::Tile`s in
                    // the same `drain()` batch arrive, so `plan()`'s prefetch
                    // tiles do not evict the first screen under the 8 MiB floor.
                    let _ = self.viewer.wanted(0..0);
                }
                self.organizer.set_document(self.viewer.page_count());

                self.refresh_page_input();
                self.sync_active_tab_slot();
                self.sync_instance_documents();

                if let Some(query) = self.options.find.take() {
                    self.find.open = true;
                    self.find.query = query;
                }

                // The find bar stays open across documents, on its query.
                if self.find.open {
                    self.search();
                }

                let print = if std::mem::take(&mut self.options.print) {
                    Task::done(Message::Print)
                } else {
                    Task::none()
                };

                return Task::batch([sidebar::reset_scroll(), print]);
            }
            engine::Event::Imported {
                request,
                info,
                first_source,
                count,
                slot,
            } => {
                let Some(pending) = self.pending_edit.as_mut() else {
                    return Task::none();
                };
                if pending.request != request || !pending.imported {
                    return Task::none();
                }
                let mut next = self.edits.current().clone();
                next.order.insert_sources(first_source, count, slot);
                self.edits.commit(next);
                pending.focus = Some(first_source);
                pending.selection = (first_source..first_source + count).collect();
                self.record_page_edit_undo();
                self.external_drop = file_drop::State {
                    settling_doc: Some(info.id),
                    ..file_drop::State::default()
                };
                let pending = self.pending_edit.take().unwrap();
                self.complete_edit(info, pending);
                self.notify(self.language.inserted_pages(count), Tone::Info);
            }
            engine::Event::Edited { request, info } => {
                let Some(pending) = self.pending_edit.as_ref() else {
                    return Task::none();
                };
                if pending.request != request || pending.imported {
                    return Task::none();
                }
                let pending = self.pending_edit.take().unwrap();
                self.complete_edit(info, pending);
            }
            engine::Event::EditFailed {
                request,
                doc,
                error,
            } => {
                let Some(pending) = self.pending_edit.as_ref() else {
                    return Task::none();
                };
                if pending.request != request || pending.doc != doc {
                    return Task::none();
                }
                let pending = self.pending_edit.take().unwrap();
                self.external_drop = file_drop::State::default();
                self.edits.restore(pending.previous);
                self.order = self.edits.current().order.clone();
                self.notify(self.language.cannot_edit(&error), Tone::Error);
            }
            engine::Event::AnnotationsLoaded { doc, loaded } => {
                if Some(doc) == current {
                    self.annotation.load_document_annotations(loaded);
                }
            }
            engine::Event::OpenFailed {
                request,
                path,
                error,
            } => {
                if !self
                    .opening
                    .as_ref()
                    .is_some_and(|opening| opening.request == request && opening.path == path)
                {
                    return Task::none();
                }
                self.opening = None;
                if !path.exists() {
                    self.remove_recent(&path);
                }
                let fallback_task = if self.tab_slots.len() > 1 && self.document().is_none() {
                    self.close_tab_now(self.active_tab)
                } else {
                    if self.document().is_none() && !self.options.demo_tabs {
                        self.tab_slots.clear();
                        self.active_tab = 0;
                    }
                    Task::none()
                };
                self.sync_instance_documents();

                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();

                self.notify(self.language.cannot_open(&name, &error), Tone::Error);
                return fallback_task;
            }
            engine::Event::Tile { doc, key, bitmap } if Some(doc) == current => {
                trace::mark("first tile received");
                self.viewer.insert_tile(key, bitmap);
            }
            engine::Event::Thumbnail { doc, page, bitmap } if Some(doc) == current => {
                self.viewer.insert_thumbnail(page, bitmap);
            }
            engine::Event::Text { doc, page, text } if Some(doc) == current => {
                self.viewer.insert_text(page, text);
            }
            engine::Event::Matches {
                doc,
                search,
                matches,
            } if Some(doc) == current && search == self.find.id => {
                self.viewer.add_matches(matches);
            }
            engine::Event::SearchDone {
                doc,
                search,
                capped,
            } if Some(doc) == current && search == self.find.id => {
                trace::note(|| format!("search done: {} matches", self.viewer.match_count()));
                self.find.searching = false;
                self.find.capped = capped;
                self.viewer.finish_search();
            }
            engine::Event::Tile { .. }
            | engine::Event::Thumbnail { .. }
            | engine::Event::Text { .. }
            | engine::Event::Matches { .. }
            | engine::Event::SearchDone { .. } => {}
            engine::Event::Progress {
                request,
                kind,
                done,
                total,
            } => {
                let job = self.pending_job_matches(request, kind, None);
                let printing = self
                    .pending_print
                    .is_some_and(|(id, doc)| id == request && Some(doc) == current);
                if !job && !printing {
                    return Task::none();
                }
                let label = match kind {
                    JobKind::Export => self
                        .language
                        .pick("正在导出 Markdown…", "Exporting Markdown…"),
                    JobKind::Print => self.language.pick("正在打印…", "Printing…"),
                    JobKind::Save => self.language.pick("正在保存 PDF…", "Saving PDF…"),
                    JobKind::Extract => self.language.pick("正在提取页面…", "Extracting pages…"),
                    JobKind::Compact => self.language.pick("正在压缩 PDF…", "Compressing PDF…"),
                    JobKind::Raster => self.language.pick("正在导出页面…", "Exporting pages…"),
                };

                self.toast = Some(Toast {
                    text: label.into(),
                    tone: Tone::Info,
                    expires: None,
                    progress: Some(done as f32 / total.max(1) as f32),
                });
            }
            engine::Event::Copied(text) => {
                if !text.is_empty() {
                    self.notify(
                        self.language.pick("已复制到剪贴板", "Copied to clipboard"),
                        Tone::Info,
                    );
                    return iced::clipboard::write(text);
                }
            }
            engine::Event::RasterEstimated {
                doc,
                request,
                bytes,
            } => self.apply_raster_estimate(doc, request, bytes),
            engine::Event::Exported { request, path } => {
                let Some(job) = self
                    .take_pending_job(request, JobKind::Export, Some(&path))
                    .or_else(|| self.take_pending_job(request, JobKind::Raster, Some(&path)))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();

                self.notify(self.language.exported_file(&name), Tone::Info);
            }
            engine::Event::Saved {
                request,
                info,
                path,
            } => {
                if Some(info.id) != current {
                    return Task::none();
                }
                if self.pending_job_matches(request, JobKind::Compact, Some(&path)) {
                    self.apply_saved_document(info);
                    return Task::none();
                }
                if !self.pending_job_matches(request, JobKind::Save, Some(&path)) {
                    return Task::none();
                }
                let job = self.pending_job.take().unwrap();
                if job.doc != info.id {
                    return Task::none();
                }
                self.apply_saved_document(info);
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(self.language.saved_file(&name), Tone::Info);
                if self.leave_after_save
                    && let Some(action) = self.leave_action.take()
                {
                    return self.finish_leave(action);
                }
            }
            engine::Event::Extracted {
                request,
                path,
                pages,
            } => {
                let Some(job) = self.take_pending_job(request, JobKind::Extract, Some(&path))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notify(self.language.extracted_pages(pages, &name), Tone::Info);
            }
            engine::Event::Compacted {
                request,
                path,
                before,
                after,
                replaced,
            } => {
                let Some(job) = self.take_pending_job(request, JobKind::Compact, Some(&path))
                else {
                    return Task::none();
                };
                if Some(job.doc) != current {
                    return Task::none();
                }
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let before_text = format_bytes(before);
                let after_text = format_bytes(after);
                let message = if !replaced {
                    self.language
                        .compact_kept_original(&after_text, &before_text)
                } else if after < before {
                    let saved = (before - after) as f64 / before as f64 * 100.0;
                    self.language
                        .compact_reduced(&name, &before_text, &after_text, saved)
                } else {
                    self.language
                        .compact_copy_not_smaller(&name, &after_text, &before_text)
                };
                self.notify(message, Tone::Info);
            }
            engine::Event::Printed { request } => {
                if !self
                    .pending_print
                    .is_some_and(|(id, doc)| id == request && Some(doc) == current)
                {
                    return Task::none();
                }
                self.pending_print = None;
                self.notify(
                    self.language.pick("已发送至打印机", "Sent to printer"),
                    Tone::Info,
                );
            }
            engine::Event::JobFailed {
                request,
                kind,
                error,
            } => {
                if let Some(job) = self.take_pending_job(request, kind, None) {
                    if Some(job.doc) != current {
                        return Task::none();
                    }
                    if kind == JobKind::Save {
                        self.leave_action = None;
                        self.leave_after_save = false;
                    }
                } else if kind == JobKind::Print
                    && self
                        .pending_print
                        .is_some_and(|(id, doc)| id == request && Some(doc) == current)
                {
                    self.pending_print = None;
                } else {
                    return Task::none();
                }
                let what = match kind {
                    JobKind::Export => self.language.pick("导出失败", "Export failed"),
                    JobKind::Print => self.language.pick("打印失败", "Print failed"),
                    JobKind::Save => self.language.pick("保存失败", "Save failed"),
                    JobKind::Extract => self.language.pick("提取失败", "Extract failed"),
                    JobKind::Compact => self.language.pick("压缩失败", "Compression failed"),
                    JobKind::Raster => self.language.pick("图片导出失败", "Image export failed"),
                };

                self.notify(self.language.job_failed(what, &error), Tone::Error);
            }
        }

        Task::none()
    }

    fn pending_job_matches(&self, request: u64, kind: JobKind, path: Option<&PathBuf>) -> bool {
        self.pending_job.as_ref().is_some_and(|job| {
            job.request == request
                && self.document().map(|doc| doc.id) == Some(job.doc)
                && job.kind == kind
                && path.is_none_or(|path| path == &job.path)
        })
    }

    fn take_pending_job(
        &mut self,
        request: u64,
        kind: JobKind,
        path: Option<&PathBuf>,
    ) -> Option<PendingJob> {
        self.pending_job_matches(request, kind, path)
            .then(|| self.pending_job.take().unwrap())
    }

    fn complete_edit(&mut self, info: Arc<DocInfo>, pending: PendingEdit) {
        let PendingEdit {
            previous,
            animation,
            focus,
            selection,
            ..
        } = pending;
        let offset = self.organizer.offset;
        let invalidated: Vec<_> = previous
            .current()
            .order
            .as_sources()
            .iter()
            .copied()
            .filter(|source| {
                rotation(previous.current(), *source) != rotation(self.edits.current(), *source)
            })
            .collect();

        let retain_canvas_position = self.viewer.single_page_canvas() && info.pages.len() > 1;
        self.viewer.set_document_after_edit(
            info.clone(),
            &previous.current().order,
            &self.edits.current().order,
            &invalidated,
        );
        self.sidebar.update_document(&info);
        self.order = self.edits.current().order.clone();
        self.viewer_order = self.edits.current().order.clone();
        self.sidebar.clamp_pages(&self.order, &self.viewer_order);
        self.organizer.set_document(self.viewer.page_count());
        self.organizer.offset = offset;
        self.organizer.clamp(self.viewer.page_count());

        let selected: Vec<_> = selection
            .into_iter()
            .filter(|source| self.edit_slot(*source).is_some())
            .collect();
        let focus_slot = focus.and_then(|source| self.edit_slot(source));

        match self.view_mode {
            ViewMode::Reader => {
                if !retain_canvas_position && let Some(slot) = focus_slot {
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::LoadedSlot {
                            page: slot,
                            top: None,
                        },
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                }
            }
            ViewMode::Organizer => {
                self.organizer.selected.clear();
                self.organizer.selected.extend(selected.iter().copied());
                self.organizer.anchor = focus
                    .filter(|source| self.edit_slot(*source).is_some())
                    .or_else(|| selected.first().copied());
                if let Some(anchor) = self.organizer.anchor {
                    self.organizer
                        .reveal_source(anchor, self.viewer.page_count(), &self.order);
                }
            }
        }

        if let Some(mut animation) = animation {
            animation.restart();
            self.edit_animation = Some(animation);
        }

        self.refresh_page_input();
        if self.find.open {
            self.search();
        }
    }

    fn apply_saved_document(&mut self, info: Arc<DocInfo>) {
        let selected: Vec<_> = self
            .organizer
            .selected
            .iter()
            .filter_map(|source| self.edit_slot(*source))
            .collect();
        let anchor = self
            .organizer
            .focused()
            .and_then(|source| self.edit_slot(source));
        self.viewer.update_document_info(info.clone());
        self.record_recent(info.path.clone());
        self.sync_active_tab_slot();
        self.sync_instance_documents();
        self.sidebar.update_document(&info);
        let saved_sources = self.viewer_order.as_sources().to_vec();
        self.annotation.remap_after_save(&saved_sources, |source| {
            self.edits.current().rotation_of(source)
        });
        self.undo_timeline.clear();
        self.redo_timeline.clear();
        self.navigation.remap_after_save(&self.viewer_order);
        self.order.reset(self.viewer.page_count());
        self.edits.reset(self.viewer.page_count());
        self.viewer_order.reset(self.viewer.page_count());
        self.sidebar.clamp_pages(&self.order, &self.viewer_order);
        if self.view_mode == ViewMode::Organizer {
            self.organizer.selected.clear();
            self.organizer.selected.extend(selected.iter().copied());
            self.organizer.anchor = anchor.or_else(|| selected.first().copied());
        }
    }

    /// Advances the scroll test by a frame; at its end, reports and quits.
    fn scroll_test_frame(&mut self, now: Instant) -> Task<Message> {
        let frames = self.options.scroll_test.unwrap_or(0) as usize;

        let Some(test) = self.scroll_test.as_mut() else {
            return Task::none();
        };

        test.intervals
            .push(now.duration_since(test.last).as_secs_f32() * 1000.0);
        test.last = now;
        test.incomplete += test.missing as u32;

        if test.intervals.len() <= frames {
            self.viewer.scroll_by(0.0, SCROLL_TEST_STEP);
            return Task::none();
        }

        // The first interval runs from the end of loading, not from a frame.
        let mut intervals = test.intervals.split_off(1);
        let incomplete = test.incomplete;
        let slowest = intervals
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(frame, _)| frame + 1);

        intervals.sort_by(f32::total_cmp);

        let at =
            |quantile: f32| intervals[((intervals.len() - 1) as f32 * quantile).round() as usize];

        trace::note(|| {
            format!(
                "scroll test: {} frames, interval p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, \
                 max {:.2} ms at frame {slowest}; {incomplete} frames with tiles in view missing",
                intervals.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.0),
            )
        });
        trace::memory("after scrolling");
        trace::note(|| self.viewer.cache_report());

        // Stay a while, to see what is still held once things have settled.
        self.scroll_test = None;
        self.options.scroll_test = None;
        self.resting_since = Some(Instant::now());

        Task::none()
    }

    #[cfg(test)]
    fn document_shortcut(&self, key: &Key, modifiers: keyboard::Modifiers) -> Option<Message> {
        use shortcuts::ShortcutAction;
        match shortcuts::resolve_document_shortcut(key, modifiers)? {
            ShortcutAction::OpenDialog => Some(Message::OpenDialog),
            ShortcutAction::Print => Some(Message::Print),
            ShortcutAction::Export => Some(Message::Export),
            ShortcutAction::ToggleSidebar => Some(Message::ToggleSidebar),
            ShortcutAction::Find => Some(Message::Find),
            ShortcutAction::SaveAs => Some(Message::SaveAs),
            ShortcutAction::Save => Some(Message::Save),
            ShortcutAction::Redo => Some(Message::Redo),
            ShortcutAction::Undo => Some(Message::Undo),
            ShortcutAction::Rotate(turns) => Some(Message::Rotate(turns)),
            ShortcutAction::StepTab(delta) => Some(Message::StepTab(delta)),
            ShortcutAction::CloseTab => Some(Message::CloseDocument),
            _ => None,
        }
    }

    fn shortcut_context(&self) -> shortcuts::ShortcutContext {
        shortcuts::ShortcutContext {
            dialog_open: self.dialog.is_some(),
            presenting: self.presenting(),
            find_open: self.find.open,
            view_mode: self.view_mode,
            annotation_mode: self.annotation.mode_open,
            annotation_selected: self.annotation.selected().is_some(),
            annotation_text_editing: self.annotation.is_text_editing(),
        }
    }

    fn key_pressed(&mut self, key: Key, modifiers: keyboard::Modifiers) -> Task<Message> {
        use shortcuts::ShortcutAction;

        let Some(action) = shortcuts::resolve(self.shortcut_context(), &key, modifiers) else {
            return Task::none();
        };

        match action {
            ShortcutAction::CloseDialog => return self.handle(Message::DialogClose),
            ShortcutAction::PresentationStep(direction) => {
                return self.presentation_step(direction);
            }
            ShortcutAction::PresentationEdge { end } => {
                let page = if end {
                    self.viewer.page_count().saturating_sub(1)
                } else {
                    0
                };
                self.navigate(navigation::Request {
                    destination: navigation::Destination::LoadedSlot { page, top: None },
                    effect: navigation::Effect::Present,
                    record: false,
                });
            }
            ShortcutAction::OpenDialog => return self.handle(Message::OpenDialog),
            ShortcutAction::Print => return self.handle(Message::Print),
            ShortcutAction::Export => return self.handle(Message::Export),
            ShortcutAction::ToggleSidebar => return self.handle(Message::ToggleSidebar),
            ShortcutAction::Find => return self.handle(Message::Find),
            ShortcutAction::Save => return self.handle(Message::Save),
            ShortcutAction::SaveAs => return self.handle(Message::SaveAs),
            ShortcutAction::Undo => return self.handle(Message::Undo),
            ShortcutAction::Redo => return self.handle(Message::Redo),
            ShortcutAction::Rotate(turns) => return self.handle(Message::Rotate(turns)),
            ShortcutAction::StepTab(delta) => return self.handle(Message::StepTab(delta)),
            ShortcutAction::CloseTab => return self.handle(Message::CloseDocument),
            ShortcutAction::StartPresentation { from_current } => {
                return self.start_presentation(from_current);
            }
            ShortcutAction::FindStep {
                step,
                switch_to_reader,
            } => {
                if switch_to_reader {
                    self.set_view(ViewMode::Reader);
                }
                return self.handle(Message::FindStep(step));
            }
            ShortcutAction::AnnotationSpaceDown => {
                self.annotation_space_held = true;
            }
            ShortcutAction::AnnotationSelectTool(tool) => {
                let effect = self.annotation.update(AnnotationMessage::SelectTool(tool));
                if effect.recorded_edit {
                    self.record_annotation_undo();
                }
                if effect.focus_document {
                    return iced::widget::operation::focus(iced::widget::Id::new("document"));
                }
            }
            ShortcutAction::AnnotationDeleteSelected => {
                if self.annotation.delete_selected() {
                    self.record_annotation_undo();
                }
            }
            ShortcutAction::AnnotationNudge { dx_px, dy_px } => {
                if let Some((source, _)) = self.annotation.selected()
                    && let Some(tf) = self.annotation_page_transform(source)
                    && self.annotation.nudge_selected(tf, dx_px, dy_px)
                {
                    self.record_annotation_undo();
                }
            }
            ShortcutAction::CopySelection => {
                if let Some((from, to, granularity)) = self.viewer.selection() {
                    self.engine.copy(from, to, granularity);
                }
            }
            ShortcutAction::ReaderSelectAll => self.viewer.select_all(),
            ShortcutAction::ZoomStep(step) => self.viewer.zoom_step(step),
            ShortcutAction::ZoomReset => return self.handle(Message::ZoomReset),
            ShortcutAction::Fit(fit) => self.viewer.set_fit(fit),
            ShortcutAction::NavigateBack => return self.handle(Message::NavigateBack),
            ShortcutAction::NavigateForward => return self.handle(Message::NavigateForward),
            ShortcutAction::StepPage(step) => self.viewer.step_page(step),
            ShortcutAction::ScrollBy { dx, dy } => self.viewer.scroll_by(dx, dy),
            ShortcutAction::ScrollViewport(ratio) => self.viewer.scroll_by_viewport(ratio),
            ShortcutAction::JumpEdge { end } => {
                self.jump(navigation::Destination::Edge { end });
            }
            ShortcutAction::OrganizerSelectAll => {
                let count = self.viewer.page_count();
                self.organizer.select_all(count, &self.order);
            }
            ShortcutAction::SetView(mode) => self.set_view(mode),
            ShortcutAction::OrganizerGridDelta(delta) => {
                let count = self.viewer.page_count();
                self.organizer.track = (self.organizer.track + delta)
                    .clamp(organizer::MIN_TRACK, organizer::MAX_TRACK);
                self.organizer.clamp(count);
            }
            ShortcutAction::OrganizerGridReset => {
                let count = self.viewer.page_count();
                self.organizer.track = organizer::DEFAULT_TRACK;
                self.organizer.clamp(count);
            }
            ShortcutAction::DeletePages => return self.handle(Message::DeletePages),
            ShortcutAction::OrganizerMove { cols, rows } => {
                let count = self.viewer.page_count();
                let columns = self.organizer.columns().max(1) as i32;
                self.organizer
                    .move_by(cols + rows * columns, count, &self.order);
            }
            ShortcutAction::OrganizerScrollViewport(ratio) => {
                let count = self.viewer.page_count();
                self.organizer
                    .scroll_by(self.organizer.size.height * ratio, count);
            }
            ShortcutAction::OrganizerEdge { end } => {
                let count = self.viewer.page_count();
                let delta = if end { count as i32 } else { -(count as i32) };
                self.organizer.move_by(delta, count, &self.order);
            }
            ShortcutAction::OrganizerOpenFocused => {
                if let Some(source) = self.organizer.focused()
                    && self.viewer_slot(source).is_some()
                {
                    self.set_view(ViewMode::Reader);
                    self.navigate(navigation::Request {
                        destination: navigation::Destination::Source(source),
                        effect: navigation::Effect::Immediate,
                        record: false,
                    });
                }
            }
        }

        Task::none()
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
        include_bytes!("../assets/icon/folio.png"),
        image::ImageFormat::Png,
    )
    .ok()?
    .into_rgba8();

    let (width, height) = icon.dimensions();

    window::icon::from_rgba(icon.into_raw(), width, height).ok()
}

pub fn run(options: Options) -> iced::Result {
    let size = options.window_size.unwrap_or(WINDOW);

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

/// Euclidean distance from `point` to the nearest point inside `rect` (`0.0` when inside).
fn distance_outside_rect(point: Point, rect: iced::Rectangle) -> f32 {
    let dx = if point.x < rect.x {
        rect.x - point.x
    } else if point.x > rect.x + rect.width {
        point.x - (rect.x + rect.width)
    } else {
        0.0
    };
    let dy = if point.y < rect.y {
        rect.y - point.y
    } else if point.y > rect.y + rect.height {
        point.y - (rect.y + rect.height)
    } else {
        0.0
    };
    dx.hypot(dy)
}

/// Spawns a fresh independent Folio Flow window opening `path` (optionally at 1-based `page`).
fn spawn_detached_window(
    path: &Path,
    page: Option<u32>,
    chrome: Option<theme::ChromeStyle>,
    light: bool,
) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--new-window");
    if light {
        cmd.arg("--light");
    }
    if let Some(style) = chrome {
        cmd.arg("--chrome").arg(match style {
            theme::ChromeStyle::MacOs => "mac",
            theme::ChromeStyle::Windows => "win",
        });
    }
    if let Some(page) = page.filter(|&p| p > 1) {
        cmd.arg("--page").arg(page.to_string());
    }
    cmd.arg(path);
    cmd.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::fixture_path;
    use crate::ui::viewer::tests::on_screen;

    /// Runs updates until `done`, as the engine's wake-ups would.
    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);

        while !done(app) {
            assert!(Instant::now() < deadline, "the view never settled");

            std::thread::sleep(Duration::from_millis(2));
            let _ = app.update(Message::Engine);
        }
    }

    fn settle_scroll(app: &mut App) {
        if app.viewer.scrolling() {
            let _ = app.update(Message::Animate(
                Instant::now() + Duration::from_millis(500),
            ));
        }
    }

    fn settle_thumbnails(app: &mut App) {
        settle(app, |app| {
            (0..app.viewer.page_count()).all(|page| app.viewer.thumbnail(page).is_some())
        });
    }

    fn seed_thumbnails(app: &mut App) {
        for page in 0..app.viewer.page_count() {
            app.viewer.insert_thumbnail(
                page,
                engine::Bitmap {
                    width: 1,
                    height: 1,
                    rgba: vec![page as u8 * 40, 99, 77, 255],
                },
            );
        }
    }

    fn assert_thumbnail_source(app: &App, slot: u32, source: u32) {
        let iced_image::Handle::Rgba { pixels, .. } = app.viewer.thumbnail(slot).unwrap() else {
            panic!("expected rgba pixels");
        };
        assert_eq!(pixels[0], source as u8 * 40);
    }

    #[test]
    fn reading_record_restores_through_the_app_open_lifecycle() {
        let record_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../TEMP/reading-app-roundtrip-{}.json",
            std::process::id()
        ));
        let (mut first, _) = App::boot(Options::default());
        first.remember_reading = true;
        first.reading_path = Some(record_path.clone());
        first.open(fixture_path());
        settle(&mut first, |app| app.viewer.document().is_some());
        let _ = first.update(Message::GoTo(1));
        let _ = first.update(Message::Viewer(Interaction::Panned { dx: 0.0, dy: 150.0 }));
        let _ = first.update(Message::Tick(Instant::now() + Duration::from_secs(5)));
        let expected = first.viewer.reading_position();
        assert!(
            !record_path.exists(),
            "Reading operations must not write a record"
        );
        let _ = first.update(Message::WindowAction(WindowAction::Close));
        assert_eq!(
            crate::reading::Store::load(&record_path).get(&fixture_path()),
            Some(expected.clone())
        );
        let (mut reopened, _) = App::boot(Options::default());
        reopened.remember_reading = true;
        reopened.reading_path = Some(record_path);
        reopened.open(fixture_path());
        settle(&mut reopened, |app| app.viewer.document().is_some());
        assert_eq!(reopened.viewer.reading_position().page, expected.page);
        assert!((reopened.viewer.reading_position().top - expected.top).abs() < 0.1);
        for size in [Size::new(900.0, 700.0), Size::new(1100.0, 850.0)] {
            let _ = reopened.update(Message::Viewer(Interaction::Resized(size)));
            assert_eq!(reopened.viewer.reading_position().page, expected.page);
        }
    }

    #[test]
    fn user_reading_record_probe_when_requested() {
        if std::env::var_os("FOLIO_READING_PROBE").is_none() {
            return;
        }
        let dir = crate::preferences::directory().unwrap();
        let path = dir.join("reading.json");
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for entry in raw["entries"].as_array().unwrap() {
            let file = PathBuf::from(entry["path"].as_str().unwrap());
            let saved = crate::reading::Store::load(&path)
                .get(&file)
                .expect("Existing user record must match its PDF");
            let (mut app, _) = App::boot(Options::default());
            app.remember_reading = true;
            app.reading_path = Some(path.clone());
            app.reading_suppressed = true;
            app.open(file);
            app.reading_suppressed = true;
            settle(&mut app, |app| app.viewer.document().is_some());
            assert_eq!(app.viewer.reading_position().page, saved.page);
            assert!((app.viewer.reading_position().top - saved.top).abs() < 1.0);
            for size in [Size::new(1100.0, 850.0), Size::new(800.0, 600.0)] {
                let _ = app.update(Message::Viewer(Interaction::Resized(size)));
                assert_eq!(app.viewer.reading_position().page, saved.page);
            }
            println!(
                "User record restored at page {}, offset {}",
                saved.page + 1,
                saved.top
            );
        }
    }

    #[test]
    fn settings_and_file_menu_work_without_a_document() {
        let (mut app, _) = App::boot(Options::default());
        let _ = app.update(Message::ToggleMore);
        assert!(app.more_open);
        let _ = app.update(Message::ShowSettings);
        assert!(!app.more_open);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Settings);
        let _ = app.update(Message::DialogConfirm);
        assert!(!app.document_busy());
        let _ = app.update(Message::ShowAbout);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::About);
    }

    #[test]
    fn middle_pan_takes_over_animations_tracks_the_mouse_and_clamps_each_axis() {
        for double in [false, true] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("hidden".into()),
                ..Options::default()
            });
            app.viewer.set_document(Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0
                    };
                    30
                ],
                outline: Vec::new(),
            }));
            app.order.reset(30);
            app.viewer_order.reset(30);
            let _ = app.update(Message::SetReadingLayout(double));
            app.viewer.zoom_to(3.0, None);
            app.viewer.scroll_by(500.0, 500.0);
            app.viewer.animate_to_page(20);
            let _ = app.update(Message::Viewer(Interaction::Panned { dx: 0.0, dy: 0.0 }));
            assert!(!app.viewer.scrolling());
            assert!(app.view_transition.is_none());
            let before = app.viewer.page_rect(0);
            let _ = app.update(Message::Viewer(Interaction::Panned {
                dx: -100.0,
                dy: -80.0,
            }));
            let after = app.viewer.page_rect(0);
            assert!((after.x - before.x - 100.0).abs() < 1.0);
            assert!((after.y - before.y - 80.0).abs() < 1.0);
            app.viewer.set_fit(Fit::Width);
            let before = app.viewer.page_rect(0);
            let _ = app.update(Message::Viewer(Interaction::Panned {
                dx: 100000.0,
                dy: -100000.0,
            }));
            let at_top = app.viewer.page_rect(0);
            assert_eq!(at_top.x, before.x, "a fitting horizontal axis stays still");
            assert!(at_top.y >= 0.0, "panning stops at the top boundary");
        }
    }

    #[test]
    fn thumbnail_click_scrolls_in_reading_but_keeps_magic_move_from_organizer() {
        for double in [false, true] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("hidden".into()),
                ..Options::default()
            });
            app.viewer.set_document(Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0
                    };
                    20
                ],
                outline: Vec::new(),
            }));
            app.order.reset(20);
            app.viewer_order.reset(20);
            app.organizer.set_document(20);
            let _ = app.update(Message::SetReadingLayout(double));
            app.viewer.go_to_page(0);
            let _ = app.update(Message::SidebarPageClicked { source: 12 });
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert_eq!(app.viewer.is_double_page(), double);
            assert_eq!(
                app.viewer.current_page(),
                0,
                "the initial frame stays in place"
            );
            assert!(app.viewer.scrolling());
            assert!(app.view_transition.is_none());
            let _ = app.update(Message::Animate(
                Instant::now() + Duration::from_millis(500),
            ));
            assert_eq!(app.viewer.current_page(), 12);
            assert!(!app.viewer.scrolling());
            let _ = app.update(Message::SetView(ViewMode::Organizer));
            let _ = app.update(Message::ToggleSidebar);
            let _ = app.update(Message::SidebarPageClicked { source: 3 });
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert_eq!(app.viewer.is_double_page(), double);
            assert_eq!(app.viewer.current_page(), 3);
            assert!(!app.viewer.scrolling());
            assert!(app.view_transition.is_some());
        }
    }

    #[test]
    fn navigation_resolves_sources_against_loaded_order_and_preserves_slot_top() {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            window_size: Some(Size::new(1200.0, 800.0)),
            ..Options::default()
        });
        app.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        }));
        app.order.reset(20);
        app.edits.reset(20);
        app.viewer_order.reset(20);
        app.order.move_source(3, 0);
        app.viewer_order.move_source(12, 0);
        app.viewer.set_viewport(Size::new(1200.0, 800.0));
        app.viewer.go_to_page(0);
        assert_eq!(app.current_page(), 0);
        assert_eq!(app.current_source(), 12);

        app.navigate(navigation::Request {
            destination: navigation::Destination::Source(3),
            effect: navigation::Effect::Smooth,
            record: false,
        });
        assert_eq!(app.current_page(), 0);
        assert!(app.viewer.scrolling());
        let _ = app.update(Message::Animate(
            Instant::now() + Duration::from_millis(500),
        ));
        assert_eq!(app.current_page(), 4);
        assert_eq!(app.current_source(), 3);
        assert!(!app.viewer.scrolling());

        app.navigate(navigation::Request {
            destination: navigation::Destination::LoadedSlot {
                page: 4,
                top: Some(180.0),
            },
            effect: navigation::Effect::Immediate,
            record: false,
        });
        assert_eq!(app.current_page(), 4);
        assert!((app.viewer.reading_position().top - 180.0).abs() < 0.01);

        app.navigate(navigation::Request {
            destination: navigation::Destination::Source(99),
            effect: navigation::Effect::Immediate,
            record: false,
        });
        assert_eq!(app.current_page(), 4);
        assert_eq!(app.current_source(), 3);
    }

    #[test]
    fn passive_scroll_observation_refreshes_page_input_without_starting_navigation() {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            window_size: Some(Size::new(1200.0, 800.0)),
            ..Options::default()
        });
        app.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                20
            ],
            outline: Vec::new(),
        }));
        app.order.reset(20);
        app.edits.reset(20);
        app.viewer_order.reset(20);
        app.viewer.set_viewport(Size::new(1200.0, 800.0));
        app.viewer.go_to_page(0);
        app.refresh_page_input();

        let _ = app.update(Message::Viewer(Interaction::ScrolledTo { fraction: 0.5 }));

        assert!(app.current_page() > 0);
        assert_eq!(app.page_input, (app.current_page() + 1).to_string());
        assert!(!app.viewer.scrolling());
        let expected = reader_wanted(&mut app.viewer, &[]);
        assert_eq!(
            app.last_wanted.as_ref().map(|(_, wanted)| wanted),
            Some(&expected)
        );
    }

    #[test]
    fn animate_drains_pending_engine_events_before_sync() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });

        let _ = app.update(Message::SetReadingLayout(true));
        let _ = app.update(Message::GoTo(2));
        assert!(app.viewer.scrolling());

        let before_received = app.viewer.wanted(0..0).received;

        // Wait until the worker emits at least one tile and flags `pending`.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.pending.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "engine should emit events after jumping"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        let _ = app.update(Message::Animate(
            Instant::now() + Duration::from_millis(500),
        ));
        assert!(!app.viewer.scrolling());
        let after_received = app.viewer.wanted(0..0).received;
        assert!(
            after_received > before_received,
            "Animate must drain pending engine tiles before sync ({after_received} <= {before_received})"
        );
    }

    #[test]
    fn immersive_toggle_restores_sidebar_and_toasts_in_both_views() {
        let (mut app, _) = App::boot(Options::default());
        for mode in [ViewMode::Reader, ViewMode::Organizer] {
            app.set_view(mode);
            let sidebar = app.sidebar.open;
            let _ = app.update(Message::ToggleImmersive);
            assert!(app.immersive);
            assert!(app.toast.as_ref().unwrap().text.contains("已进入沉浸模式"));
            assert_eq!(app.sidebar.open, sidebar);
            let _ = app.update(Message::ToggleImmersive);
            assert!(!app.immersive);
            assert!(app.toast.as_ref().unwrap().text.contains("已退出沉浸模式"));
            assert_eq!(app.sidebar.open, sidebar);
            assert_eq!(app.view_mode, mode);
        }
        let _ = app.update(Message::SetReadingLayout(true));
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert!(app.viewer.is_double_page());
        let _ = app.update(Message::SetReadingLayout(false));
        assert!(!app.viewer.is_double_page());
    }

    #[test]
    fn presentation_starts_from_first_or_current_and_restores_reading_state() {
        for (from_current, expected) in [(false, 0), (true, 7)] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("hidden".into()),
                window_size: Some(Size::new(1200.0, 800.0)),
                ..Options::default()
            });
            app.viewer.set_document(Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0,
                    };
                    20
                ],
                outline: Vec::new(),
            }));
            app.order.reset(20);
            app.viewer_order.reset(20);
            app.viewer.set_viewport(Size::new(1200.0, 800.0));
            app.viewer.set_double_page(true);
            app.viewer.zoom_to(1.4, None);
            app.viewer.go_to_page(7);
            let before = app.viewer.reading_position();
            let _ = app.update(Message::ToggleImmersive);
            assert!(app.immersive);
            let modifiers = if from_current {
                keyboard::Modifiers::SHIFT
            } else {
                keyboard::Modifiers::default()
            };

            let _ = app.key_pressed(Key::Named(Named::F5), modifiers);

            assert!(app.presenting());
            assert!(app.immersive);
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert!(app.viewer.is_presenting());
            assert!(!app.viewer.is_double_page());
            assert_eq!(app.viewer.fit(), Fit::Page);
            assert_eq!(app.viewer.current_page(), expected);
            assert!(!app.presentation.as_ref().unwrap().cursor_visible);
            assert!(app.presentation.as_ref().unwrap().mouse_since.is_some());

            let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
            let _ = app.update(Message::PresentationMouseMoved);
            assert!(!app.presentation.as_ref().unwrap().cursor_visible);

            app.presentation.as_mut().unwrap().mouse_since =
                Some(Instant::now() - presentation::PRESENTATION_CURSOR_SETTLE);
            let _ = app.update(Message::PresentationMouseMoved);
            assert!(app.presentation.as_ref().unwrap().cursor_visible);
            let since = app.presentation.as_ref().unwrap().mouse_since.unwrap();
            let _ = app.update(Message::Tick(since + Duration::from_millis(2999)));
            assert!(app.presentation.as_ref().unwrap().cursor_visible);
            let _ = app.update(Message::Tick(
                since + presentation::PRESENTATION_CURSOR_IDLE,
            ));
            assert!(!app.presentation.as_ref().unwrap().cursor_visible);

            let _ = app.update(Message::PresentationMouseMoved);
            assert!(app.presentation.as_ref().unwrap().cursor_visible);

            let _ = app.key_pressed(
                Key::Named(Named::ArrowRight),
                keyboard::Modifiers::default(),
            );
            assert_eq!(app.viewer.current_page(), expected + 1);

            let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
            assert_eq!(app.viewer.current_page(), expected + 2);

            let _ = app.key_pressed(Key::Named(Named::End), keyboard::Modifiers::default());
            assert_eq!(app.viewer.current_page(), 19);

            let sidebar = app.sidebar.open;
            app.more_open = true;
            for key in ["o", "p", "e", "b", "f", "r"] {
                let _ = app.key_pressed(Key::Character(key.into()), keyboard::Modifiers::COMMAND);
            }
            assert_eq!(app.viewer.current_page(), 19);
            assert!(app.more_open);
            assert_eq!(app.sidebar.open, sidebar);
            assert!(app.dialog.is_none());
            assert!(!app.find.open);
            assert!(!app.edits.dirty());
            assert!(!app.document_busy());

            let _ = app.update(Message::Escape);

            assert!(!app.presenting());
            assert!(!app.viewer.is_presenting());
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert!(app.viewer.is_double_page());
            assert_eq!(app.viewer.fit(), Fit::Manual);
            assert!(app.immersive);
            let after = app.viewer.reading_position();
            assert_eq!(app.viewer.current_page(), 19);
            assert_eq!(after.zoom, before.zoom);
            assert_eq!(after.fit, before.fit);
            assert_eq!(after.double, before.double);
        }
    }

    #[test]
    fn shift_f5_uses_the_focused_organizer_page_and_escape_restores_organizer() {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        app.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                12
            ],
            outline: Vec::new(),
        }));
        app.order.reset(12);
        app.viewer_order.reset(12);
        app.organizer.set_document(12);
        app.view_mode = ViewMode::Organizer;
        app.organizer
            .select(5, keyboard::Modifiers::default(), &app.order);

        let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::SHIFT);

        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_page(), 5);
        let _ = app.key_pressed(
            Key::Named(Named::ArrowRight),
            keyboard::Modifiers::default(),
        );
        let _ = app.key_pressed(
            Key::Named(Named::ArrowRight),
            keyboard::Modifiers::default(),
        );
        assert_eq!(app.viewer.current_page(), 7);
        let _ = app.update(Message::Escape);
        assert_eq!(app.view_mode, ViewMode::Organizer);
        assert_eq!(app.viewer.current_page(), 7);
        assert_eq!(app.organizer.focused(), Some(7));
    }

    #[test]
    fn shift_f5_after_reorder_uses_only_the_focused_source_in_a_multi_selection() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let opened = app.document().unwrap().id;
        let _ = app.update(Message::OrganizerDrag {
            source: 0,
            slot: 2,
            scroll: 0.0,
            commit: true,
        });
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        assert_eq!(app.order.as_sources(), &[1, 2, 0]);
        assert_eq!(app.viewer_order.as_sources(), &[1, 2, 0]);

        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.update(Message::OrganizerClicked {
            slot: 0,
            modifiers: keyboard::Modifiers::default(),
            double_click: false,
        });
        let _ = app.update(Message::OrganizerClicked {
            slot: 2,
            modifiers: keyboard::Modifiers::COMMAND,
            double_click: false,
        });
        assert_eq!(app.organizer.selected.len(), 2);
        assert_eq!(app.organizer.focused(), Some(0));
        let selected = app.organizer.selected.clone();

        let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::SHIFT);

        assert_eq!(app.viewer.current_page(), 2);
        assert_eq!(app.viewer_source(2), 0);
        assert_eq!(app.organizer.selected, selected);
        let _ = app.key_pressed(Key::Named(Named::Home), keyboard::Modifiers::default());
        assert_eq!(app.viewer.current_page(), 0);
        let _ = app.key_pressed(Key::Named(Named::End), keyboard::Modifiers::default());
        assert_eq!(app.viewer.current_page(), 2);

        let _ = app.update(Message::Escape);

        assert_eq!(app.view_mode, ViewMode::Organizer);
        assert_eq!(app.viewer.current_page(), 2);
        assert_eq!(app.organizer.focused(), Some(0));
        assert_eq!(app.organizer.selected, [0].into());
    }

    #[test]
    fn presentation_ignores_tab_and_queued_layout_changes_then_restores_reading() {
        for immersive in [false, true] {
            let (mut app, _) = App::boot(Options {
                sidebar: Some("hidden".into()),
                ..Options::default()
            });
            app.viewer.set_document(Arc::new(engine::DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![
                    engine::PageSize {
                        width: 612.0,
                        height: 792.0,
                    };
                    3
                ],
                outline: Vec::new(),
            }));
            app.order.reset(3);
            app.viewer_order.reset(3);
            app.viewer.set_double_page(true);
            app.viewer.zoom_to(1.75, None);
            app.viewer.go_to_page(1);
            app.immersive = immersive;

            let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::default());
            assert!(app.presenting());
            assert!(app.immersive);
            assert!(app.viewer.is_presenting());
            assert!(!app.viewer.is_double_page());
            let page = app.viewer.current_page();

            for status in [iced::event::Status::Ignored, iced::event::Status::Captured] {
                for _ in 0..2 {
                    let message = escape(
                        iced_test::simulator::press_key(Key::Named(Named::Tab), None),
                        status,
                        window::Id::unique(),
                    )
                    .unwrap();
                    assert!(matches!(message, Message::ToggleImmersive));
                    let _ = app.update(message);
                }
            }
            let _ = app.update(Message::ToggleImmersive);
            let _ = app.update(Message::SetReadingLayout(true));
            let _ = app.update(Message::SetView(ViewMode::Organizer));

            assert!(app.presentation.is_some());
            assert!(app.viewer.is_presenting());
            assert!(app.immersive);
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert!(!app.viewer.is_double_page());
            assert_eq!(app.viewer.current_page(), page);

            let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
            let end_page = app.viewer.current_page();
            assert_ne!(end_page, page);
            let message = escape(
                iced_test::simulator::press_key(Key::Named(Named::Escape), None),
                iced::event::Status::Captured,
                window::Id::unique(),
            )
            .unwrap();
            let _ = app.update(message);

            assert!(!app.presenting());
            assert!(!app.viewer.is_presenting());
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert_eq!(app.immersive, immersive);
            assert!(app.viewer.is_double_page());
            assert_eq!(app.viewer.zoom(), 1.75);
            assert_eq!(app.viewer.current_page(), end_page);
        }
    }

    #[test]
    fn dialog_and_find_field_key_boundaries_preserve_baseline_dispatch() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.show_dialog(dialog::Kind::Compress);
        let serial = app.dialog_serial;
        let _ = app.key_pressed(Key::Named(Named::Tab), keyboard::Modifiers::default());
        assert_eq!(app.dialog_serial, serial);
        assert!(!app.immersive);
        let tab = escape(
            iced_test::simulator::press_key(Key::Named(Named::Tab), None),
            iced::event::Status::Captured,
            window::Id::unique(),
        )
        .unwrap();
        let _ = app.update(tab);
        assert_eq!(app.dialog_serial, serial);
        assert!(!app.immersive);
        assert!(app.dialog.is_some());

        let sidebar = app.sidebar.open;
        app.more_open = true;
        for key in ["o", "p", "e", "b", "f", "r"] {
            let _ = app.key_pressed(Key::Character(key.into()), keyboard::Modifiers::COMMAND);
        }
        assert_eq!(app.dialog_serial, serial);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Compress);
        assert_eq!(app.sidebar.open, sidebar);
        assert!(app.more_open);
        assert!(!app.find.open);
        assert!(!app.edits.dirty());

        let _ = app.key_pressed(Key::Named(Named::Escape), keyboard::Modifiers::default());
        assert_eq!(app.dialog_serial, serial + 1);
        let end = app.dialog_motion.started + Duration::from_millis(200);
        let _ = app.handle(Message::Animate(end));
        assert!(app.dialog.is_none());

        let _ = app.update(Message::Find);
        assert!(app.find.open);
        let _ = app.key_pressed(Key::Named(Named::Tab), keyboard::Modifiers::default());
        assert!(!app.immersive);
        let tab = escape(
            iced_test::simulator::press_key(Key::Named(Named::Tab), None),
            iced::event::Status::Captured,
            window::Id::unique(),
        )
        .unwrap();
        let _ = app.update(tab);
        assert!(app.immersive);
        assert!(app.find.open);

        let escape_message = escape(
            iced_test::simulator::press_key(Key::Named(Named::Escape), None),
            iced::event::Status::Captured,
            window::Id::unique(),
        )
        .unwrap();
        let _ = app.update(escape_message);
        assert!(!app.find.open);
    }

    #[test]
    fn baseline_dialog_escape_has_one_or_two_consumers_by_capture_status() {
        for (status, closes) in [
            (iced::event::Status::Ignored, 2),
            (iced::event::Status::Captured, 1),
        ] {
            let (mut app, _) = App::boot(Options {
                file: Some(fixture_path()),
                ..Options::default()
            });
            settle(&mut app, |app| app.document().is_some());
            app.show_dialog(dialog::Kind::Compress);
            let serial = app.dialog_serial;

            if matches!(status, iced::event::Status::Ignored) {
                let _ = app.key_pressed(Key::Named(Named::Escape), keyboard::Modifiers::default());
            }
            let message = escape(
                iced_test::simulator::press_key(Key::Named(Named::Escape), None),
                status,
                window::Id::unique(),
            )
            .unwrap();
            let _ = app.update(message);
            assert_eq!(app.dialog_serial, serial + closes);

            let end = app.dialog_motion.started + Duration::from_millis(200);
            let _ = app.handle(Message::Animate(end));
            assert!(app.dialog.is_none());
        }
    }

    #[test]
    fn presentation_does_not_render_a_pending_toast() {
        let (mut app, _) = App::boot(Options {
            sidebar: Some("hidden".into()),
            window_size: Some(Size::new(1200.0, 800.0)),
            ..Options::default()
        });
        app.viewer.set_document(Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![engine::PageSize {
                width: 612.0,
                height: 792.0,
            }],
            outline: Vec::new(),
        }));
        app.order.reset(1);
        app.viewer_order.reset(1);
        let _ = app.key_pressed(Key::Named(Named::F5), keyboard::Modifiers::default());
        let hash =
            std::env::temp_dir().join(format!("folio-presentation-toast-{}", std::process::id()));
        let hash_file = std::env::temp_dir().join(format!(
            "folio-presentation-toast-{}-tiny-skia.sha256",
            std::process::id()
        ));
        if hash_file.exists() {
            std::fs::remove_file(&hash_file).unwrap();
        }
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1200.0, 800.0),
            ui::view(&app),
        );
        simulator
            .snapshot(&app.theme())
            .unwrap()
            .matches_hash(&hash)
            .unwrap();
        drop(simulator);

        app.notify("must stay hidden", Tone::Info);
        assert!(app.toast.is_some());
        let mut simulator = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            Size::new(1200.0, 800.0),
            ui::view(&app),
        );
        assert!(
            simulator
                .snapshot(&app.theme())
                .unwrap()
                .matches_hash(&hash)
                .unwrap()
        );
        std::fs::remove_file(hash_file).unwrap();
    }

    #[test]
    fn v038_transition_snapshots_when_requested() {
        if std::env::var_os("FOLIO_V038_SNAPSHOTS").is_none() {
            return;
        }
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            sidebar: Some("hidden".into()),
            window_size: Some(Size::new(1360.0, 870.0)),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.change_view(ViewMode::Organizer, None);
        app.view_transition = None;
        app.sync();
        settle_thumbnails(&mut app);
        app.palette = Palette::DARK;
        let directory = format!("target/v038-reviewed/{}", std::process::id());
        std::fs::create_dir_all(&directory).unwrap();
        for (from, to) in [(0, 1), (1, 0), (0, 2), (2, 0), (1, 2), (2, 1)] {
            let mode = |value| {
                if value == 2 {
                    ViewMode::Organizer
                } else {
                    ViewMode::Reader
                }
            };
            app.change_view(mode(from), (from != 2).then_some(from == 1));
            app.view_transition = None;
            app.motion.view = Tween::new(1.0);
            app.viewer.go_to_start();
            app.sync();
            settle(&mut app, |app| {
                app.view_mode == ViewMode::Organizer || app.viewer.is_complete()
            });
            app.change_view(mode(to), (to != 2).then_some(to == 1));
            app.sync();
            settle(&mut app, |app| {
                app.view_mode == ViewMode::Organizer || app.viewer.is_complete()
            });
            let start = app.view_transition.as_ref().unwrap().progress.started;
            for elapsed in [0, 115, 230, 345, 500] {
                if elapsed != 0 {
                    let _ = app.handle(Message::Animate(start + Duration::from_millis(elapsed)));
                }
                let mut simulator = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: ui::font(),
                        ..iced::Settings::default()
                    },
                    app.window_size,
                    ui::view(&app),
                );
                simulator
                    .snapshot(&app.theme())
                    .unwrap()
                    .matches_image(format!("{directory}/{from}-{to}-{elapsed}.png"))
                    .unwrap();
            }
        }
    }

    #[test]
    fn v037_visual_snapshots_when_requested() {
        if std::env::var_os("FOLIO_V037_SNAPSHOTS").is_none() {
            return;
        }
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.palette = Palette::DARK;
        let directory = format!("target/v037-reviewed/{}", std::process::id());
        std::fs::create_dir_all(&directory).unwrap();
        for (name, mode, double, immersive) in [
            ("single", ViewMode::Reader, false, false),
            ("double", ViewMode::Reader, true, false),
            ("immersive", ViewMode::Reader, true, true),
            ("organizer", ViewMode::Organizer, true, false),
        ] {
            app.set_view(mode);
            app.viewer.set_double_page(double);
            app.immersive = false;
            app.toast = None;
            if immersive {
                let _ = app.update(Message::ToggleImmersive);
            }
            app.motion.view = Tween::new(1.0);
            app.view_transition = None;
            app.viewer.set_viewport(if immersive {
                Size::new(1360.0, 870.0)
            } else {
                ui::page_view_size(Size::new(1360.0, 870.0), 0.0, None)
            });
            app.organizer.set_size(
                Size::new(1360.0, 768.0),
                app.viewer.page_count(),
                &app.order,
            );
            app.sync();
            settle(&mut app, |app| {
                if mode == ViewMode::Reader {
                    app.viewer.is_complete()
                } else {
                    (0..app.viewer.page_count()).all(|page| app.viewer.thumbnail(page).is_some())
                }
            });
            let mut simulator = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                Size::new(1360.0, 870.0),
                ui::view(&app),
            );
            simulator
                .snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("{directory}/{name}.png"))
                .unwrap();
        }
    }

    #[test]
    fn external_drop_preview_snapshots_when_requested() {
        if std::env::var_os("FOLIO_IMPORT_SNAPSHOTS").is_none() {
            return;
        }
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        settle_thumbnails(&mut app);
        for (zone, mode) in [
            (file_drop::Zone::Sidebar, ViewMode::Reader),
            (file_drop::Zone::Organizer, ViewMode::Organizer),
        ] {
            let _ = app.update(Message::SetView(mode));
            app.motion.view = Tween::new(1.0);
            app.motion.sidebar.value = if zone == file_drop::Zone::Sidebar {
                1.0
            } else {
                0.0
            };
            app.external_drop = file_drop::State {
                path: Some(PathBuf::from("example.png")),
                hovering: true,
                target: Some(file_drop::Target { zone, slot: 1 }),
                ..file_drop::State::default()
            };
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                Size::new(1360.0, 870.0),
                ui::view(&app),
            );
            ui.snapshot(&app.theme())
                .unwrap()
                .matches_image(format!("target/import-preview-reviewed/{zone:?}.png"))
                .unwrap();
        }
    }

    #[test]
    fn switching_documents_offers_cancel_or_save_before_continuing() {
        let path = std::env::temp_dir().join(format!("folio-leave-{}.pdf", std::process::id()));
        std::fs::copy(fixture_path(), &path).unwrap();
        let (mut app, _) = App::boot(Options {
            file: Some(path.clone()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let _ = app.update(Message::Rotate(1));
        settle(&mut app, |app| !app.document_busy());
        assert!(app.edits.dirty());

        // Closing a dirty document offers Cancel or Save before closing.
        let _ = app.update(Message::CloseDocument);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
        assert_eq!(app.document().unwrap().path, path);
        let _ = app.update(Message::DialogClose);
        assert!(app.leave_action.is_none());
        assert!(app.edits.dirty());
        let _ = app.update(Message::CloseDocument);
        let _ = app.update(Message::LeaveChoice(LeaveChoice::Save));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_none()
        });
        assert!(!app.edits.dirty());
        let saved = crate::engine::tests::open_path(path.clone());
        assert_eq!(
            saved.doc.pages[0],
            engine::PageSize {
                width: 792.0,
                height: 612.0
            }
        );
        drop(saved);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn external_image_drop_previews_then_inserts_and_undoes_as_one_edit() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let bounds = Rectangle::new(Point::new(20.0, 158.0), Size::new(222.0, 500.0));
        let _ = app.update(Message::SidebarPagesFrame {
            size: bounds.size(),
            bounds,
            animating: false,
        });
        settle_thumbnails(&mut app);
        seed_thumbnails(&mut app);
        let image_path =
            std::env::temp_dir().join(format!("folio-app-drop-{}.png", std::process::id()));
        image::RgbImage::from_pixel(100, 60, image::Rgb([20, 100, 210]))
            .save(&image_path)
            .unwrap();
        let id = app.document().unwrap().id;
        let point = Point::new(100.0, 160.0);
        let _ = app.handle(Message::FileHovered(image_path.clone()));
        let _ = app.handle(Message::ExternalPosition(Some(point)));
        assert_eq!(
            app.external_drop.target,
            Some(file_drop::Target {
                zone: file_drop::Zone::Sidebar,
                slot: 0
            })
        );
        assert_eq!(app.document().unwrap().id, id);
        assert!(!app.edits.can_undo());
        assert_thumbnail_source(&app, 0, 0);
        let _ = app.update(Message::DropAt {
            path: image_path.clone(),
            point: Some(point),
        });
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.viewer.page_count(), 4);
        assert_eq!(app.order.as_sources(), &[3, 0, 1, 2]);
        assert!(app.edits.dirty());
        assert_thumbnail_source(&app, 1, 0);
        let _ = app.update(Message::Undo);
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.order.as_sources(), &[0, 1, 2]);
        assert!(!app.edits.dirty());
        assert!(!app.edits.can_undo());
        let _ = app.update(Message::Redo);
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.viewer.page_count(), 4);
        assert!(app.edits.dirty());
        std::fs::remove_file(image_path).unwrap();
    }

    #[test]
    fn single_page_fit_width_button_resets_zoom_and_pan() {
        for (width, height) in [(400.0, 900.0), (1200.0, 400.0)] {
            let (mut app, _) = App::boot(Options::default());
            app.viewer.set_viewport(Size::new(800.0, 600.0));
            app.viewer.set_document(Arc::new(DocInfo {
                id: 1,
                path: PathBuf::new(),
                title: String::new(),
                pages: vec![engine::PageSize { width, height }],
                outline: Vec::new(),
            }));
            app.viewer.zoom_by(3.0, Some(Point::new(270.0, 200.0)));
            for _ in 0..2 {
                app.viewer.scroll_by(10000.0, 10000.0);
                let _ = app.handle(Message::Fit(Fit::Width));
                let rect = app.viewer.page_rect(0);
                assert_eq!(app.viewer.fit(), Fit::Width);
                assert!((rect.center_x() - 400.0).abs() < 1.1);
                assert!(rect.width > 700.0 && rect.width <= 800.0);
                if height > width {
                    assert!(rect.y >= 0.0 && rect.y < 50.0);
                } else {
                    assert!((rect.center_y() - 300.0).abs() < 1.1);
                }
            }
        }
    }

    #[test]
    fn image_open_drop_undo_and_save_preserve_original() {
        let root = std::env::temp_dir().join(format!("folio-image-session-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("scan.PNG");
        image::RgbImage::from_pixel(80, 40, image::Rgb([43, 67, 89]))
            .save(&source)
            .unwrap();
        let original = std::fs::read(&source).unwrap();
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |a| a.document().is_some());
        let _ = app.update(Message::SetReadingLayout(true));
        let sidebar = app.sidebar.open;
        let _ = app.update(Message::DropAt {
            path: source.clone(),
            point: Some(Point::new(800., 400.)),
        });
        settle(&mut app, |a| a.document().is_some_and(|d| d.path == source));
        assert_eq!(app.viewer.page_count(), 1);
        assert!(!app.viewer.is_double_page() && !app.sidebar.open);
        assert_eq!(app.viewer.fit(), Fit::Page);
        app.toast = None;
        let _ = app.update(Message::Save);
        assert!(app.toast.is_none() && app.pending_job.is_none());
        let _ = app.update(Message::ToggleSidebar);
        let bounds = Rectangle::new(Point::new(20.0, 158.0), Size::new(222.0, 500.0));
        let _ = app.update(Message::SidebarPagesFrame {
            size: bounds.size(),
            bounds,
            animating: false,
        });
        let _ = app.update(Message::DropAt {
            path: fixture_path(),
            point: Some(Point::new(100., 160.)),
        });
        settle(&mut app, |a| !a.document_busy());
        assert_eq!(app.viewer.page_count(), 4);
        let _ = app.update(Message::Undo);
        settle(&mut app, |a| !a.document_busy());
        assert!(!app.edits.dirty());
        let _ = app.update(Message::Redo);
        settle(&mut app, |a| !a.document_busy());
        assert!(app.edits.dirty());
        let id = app.document().unwrap().id;
        let broken = root.join("broken.jpg");
        std::fs::write(&broken, b"invalid").unwrap();
        app.open(broken);
        settle(&mut app, |a| a.opening.is_none());
        assert_eq!(app.document().unwrap().id, id);
        assert!(app.edits.dirty());
        let _ = app.update(Message::Save);
        let serial = app.dialog_serial;
        let _ = app.update(Message::SaveTo {
            doc: id,
            serial,
            path: Some(source.clone()),
        });
        settle(&mut app, |a| !a.document_busy());
        assert!(app.edits.dirty());
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let pdf = root.join("combined.pdf");
        let _ = app.update(Message::SaveTo {
            doc: id,
            serial,
            path: Some(pdf.clone()),
        });
        settle(&mut app, |a| !a.document_busy());
        assert_eq!(app.document().unwrap().path, pdf);
        assert!(!app.edits.dirty());
        app.open(pdf.clone());
        settle(&mut app, |a| a.opening.is_none());
        assert_eq!(app.viewer.page_count(), 4);
        assert_eq!(app.sidebar.open, sidebar);
        assert!(app.viewer.is_double_page());
        assert_eq!(std::fs::read(source).unwrap(), original);
    }

    #[test]
    fn failed_external_drop_preserves_document_and_history() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            organizer: true,
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let bounds = Rectangle::new(Point::new(0.0, 102.0), Size::new(1360.0, 700.0));
        let _ = app.update(Message::OrganizerFrame {
            size: bounds.size(),
            bounds,
            animating: false,
        });
        let original = app.document().unwrap().id;
        let path =
            std::env::temp_dir().join(format!("folio-broken-drop-{}.pdf", std::process::id()));
        std::fs::write(&path, b"not a pdf").unwrap();
        let _ = app.update(Message::DropAt {
            path: path.clone(),
            point: Some(Point::new(200.0, 200.0)),
        });
        settle(&mut app, |app| !app.document_busy());
        assert_eq!(app.document().unwrap().id, original);
        assert_eq!(app.viewer.page_count(), 3);
        assert!(!app.edits.can_undo());
        assert!(!app.edits.dirty());
        assert!(app.external_drop.target.is_none());
        assert!(matches!(app.toast.as_ref().unwrap().tone, Tone::Error));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn dialogs_block_edit_shortcuts_and_ignore_stale_results() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.show_dialog(dialog::Kind::Compress);
        let serial = app.dialog_serial;
        let doc = app.document().unwrap().id;
        let _ = app.key_pressed(Key::Character("r".into()), keyboard::Modifiers::COMMAND);
        assert!(!app.edits.dirty());
        assert!(!app.document_busy());
        app.estimate_revision = 20;
        let _ = app.engine_event(engine::Event::RasterEstimated {
            doc,
            request: 19,
            bytes: Ok(123),
        });
        assert!(app.dialog.as_ref().unwrap().estimate.is_none());
        let _ = app.engine_event(engine::Event::RasterEstimated {
            doc,
            request: 20,
            bytes: Ok(456),
        });
        assert!(matches!(
            app.dialog.as_ref().unwrap().estimate,
            Some(Ok(456))
        ));
        let _ = app.handle(Message::DialogClose);
        let _ = app.handle(Message::DialogDestination {
            doc,
            serial,
            operation: dialog::Operation::Markdown,
            pages: None,
            path: Some(PathBuf::from("must-not-be-written.md")),
        });
        assert!(!app.document_busy());
        let end = app.dialog_motion.started + Duration::from_millis(250);
        let _ = app.handle(Message::Animate(end));
        assert!(app.dialog.is_none());
        assert!(!app.dialog_motion.is_active(end));
    }

    #[test]
    fn document_shortcuts_route_shared_business_and_edit_actions() {
        let (app, _) = App::boot(Options::default());
        let command = keyboard::Modifiers::COMMAND;
        let command_shift = command | keyboard::Modifiers::SHIFT;

        assert!(matches!(
            app.document_shortcut(&Key::Character("o".into()), command),
            Some(Message::OpenDialog)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("p".into()), command),
            Some(Message::Print)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("e".into()), command),
            Some(Message::Export)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("b".into()), command),
            Some(Message::ToggleSidebar)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("f".into()), command),
            Some(Message::Find)
        ));
        assert!(
            app.document_shortcut(&Key::Character("f".into()), keyboard::Modifiers::default())
                .is_none()
        );
        assert!(matches!(
            app.document_shortcut(&Key::Character("s".into()), command),
            Some(Message::Save)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("s".into()), command_shift),
            Some(Message::SaveAs)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("z".into()), command),
            Some(Message::Undo)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("z".into()), command_shift),
            Some(Message::Redo)
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("r".into()), command),
            Some(Message::Rotate(1))
        ));
        assert!(matches!(
            app.document_shortcut(&Key::Character("r".into()), command_shift),
            Some(Message::Rotate(-1))
        ));
    }

    #[test]
    fn shared_document_shortcuts_keep_reader_and_organizer_behavior() {
        for mode in [ViewMode::Reader, ViewMode::Organizer] {
            let (mut app, _) = App::boot(Options {
                file: Some(fixture_path()),
                ..Options::default()
            });
            settle(&mut app, |app| app.document().is_some());
            let _ = app.update(Message::SetView(mode));

            app.more_open = true;
            let _ = app.key_pressed(Key::Character("o".into()), keyboard::Modifiers::COMMAND);
            assert!(!app.more_open);
            let _ = app.key_pressed(Key::Character("p".into()), keyboard::Modifiers::COMMAND);
            assert!(!app.document_busy());

            let _ = app.key_pressed(Key::Character("e".into()), keyboard::Modifiers::COMMAND);
            assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Export);
            app.dialog = None;

            let sidebar = app.sidebar.open;
            let _ = app.key_pressed(Key::Character("b".into()), keyboard::Modifiers::COMMAND);
            assert_eq!(app.sidebar.open, !sidebar);

            let _ = app.key_pressed(Key::Character("f".into()), keyboard::Modifiers::COMMAND);
            assert_eq!(app.view_mode, ViewMode::Reader);
            assert!(app.find.open);
        }
    }

    #[test]
    fn find_shortcuts_reuse_step_messages_and_preserve_shift_direction() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
        assert!(app.find.open);

        let matches = || {
            vec![
                engine::Match {
                    page: 0,
                    start: 0,
                    rects: vec![engine::text::Rect {
                        x0: 100.0,
                        y0: 100.0,
                        x1: 150.0,
                        y1: 112.0,
                    }],
                },
                engine::Match {
                    page: 0,
                    start: 1,
                    rects: vec![engine::text::Rect {
                        x0: 100.0,
                        y0: 300.0,
                        x1: 150.0,
                        y1: 312.0,
                    }],
                },
            ]
        };
        app.viewer.add_matches(matches());
        app.viewer.finish_search();
        assert_eq!(app.viewer.current_match(), Some(1));

        let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
        assert_eq!(app.viewer.current_match(), Some(2));
        let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::SHIFT);
        assert_eq!(app.viewer.current_match(), Some(1));
        let _ = app.key_pressed(Key::Character("g".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.viewer.current_match(), Some(2));
        let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::default());
        assert_eq!(app.viewer.current_match(), Some(1));

        app.modifiers = keyboard::Modifiers::SHIFT;
        let _ = app.handle(Message::FindSubmit);
        assert_eq!(app.viewer.current_match(), Some(2));
        app.modifiers = keyboard::Modifiers::default();
        let _ = app.handle(Message::FindSubmit);
        assert_eq!(app.viewer.current_match(), Some(1));

        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Character("g".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_match(), Some(2));
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_match(), Some(1));
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::default());
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_match(), Some(2));
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Named(Named::Enter), keyboard::Modifiers::SHIFT);
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_match(), Some(1));

        let _ = app.update(Message::Escape);
        assert!(!app.find.open);
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Named(Named::F3), keyboard::Modifiers::default());
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert!(app.find.open);
    }

    #[test]
    fn context_specific_digit_shortcuts_keep_their_distinct_actions() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());

        app.viewer.zoom_to(2.0, None);
        let _ = app.key_pressed(Key::Character("0".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.viewer.zoom(), 1.0);

        app.viewer.set_fit(Fit::Page);
        let _ = app.key_pressed(Key::Character("1".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.viewer.fit(), Fit::Width);
        let _ = app.key_pressed(Key::Character("2".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.viewer.fit(), Fit::Page);

        let _ = app.update(Message::SetView(ViewMode::Organizer));
        app.organizer.track = organizer::DEFAULT_TRACK + 40.0;
        let _ = app.key_pressed(Key::Character("0".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.organizer.track, organizer::DEFAULT_TRACK);
        let _ = app.key_pressed(Key::Character("1".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.view_mode, ViewMode::Reader);

        let _ = app.update(Message::SetView(ViewMode::Organizer));
        let _ = app.key_pressed(Key::Character("2".into()), keyboard::Modifiers::COMMAND);
        assert_eq!(app.view_mode, ViewMode::Organizer);
    }

    #[test]
    fn edits_undo_redo_and_save_through_the_app() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let opened = app.document().unwrap().id;
        app.sidebar.tab = sidebar::Tab::Pages;
        settle_thumbnails(&mut app);
        seed_thumbnails(&mut app);

        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        assert!(app.edits.dirty());
        assert!(app.edit_animation.is_some());
        assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
        assert!(app.viewer.thumbnail(0).is_none());
        assert_thumbnail_source(&app, 1, 1);
        assert_thumbnail_source(&app, 2, 2);
        let rotated = app.document().unwrap().id;

        let _ = app.handle(Message::Undo);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != rotated)
        });
        assert!(!app.edits.dirty());

        let restored = app.document().unwrap().id;
        let _ = app.handle(Message::Redo);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != restored)
        });
        assert!(app.edits.dirty());
        app.sidebar.show(sidebar::Tab::Outline);

        let saved = std::env::temp_dir().join(format!("folio-app-save-{}.pdf", std::process::id()));
        let doc = app.document().unwrap().id;
        let serial = app.dialog_serial;
        let _ = app.handle(Message::SaveTo {
            doc,
            serial,
            path: Some(saved),
        });
        settle(&mut app, |app| {
            !app.document_busy()
                && app
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.text.starts_with("已保存"))
        });
        assert!(!app.edits.dirty());
        assert_eq!(app.viewer.page_count(), 3);
        assert_eq!(app.sidebar.tab, sidebar::Tab::Outline);

        let before_delete = app.document().unwrap().id;
        let _ = app.handle(Message::DeletePages);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
        });
        assert_eq!(app.viewer.page_count(), 2);
        assert!(app.edit_animation.is_some());
        assert_thumbnail_source(&app, 0, 1);
        assert_thumbnail_source(&app, 1, 2);

        let deleted = app.document().unwrap().id;
        let _ = app.handle(Message::Undo);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != deleted)
        });
        assert_eq!(app.viewer.page_count(), 3);
    }

    #[test]
    fn raster_export_completion_clears_its_pending_job() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let doc = app.document().unwrap().id;
        let path =
            std::env::temp_dir().join(format!("folio-app-raster-{}.pdf", std::process::id()));
        app.pending_job = Some(PendingJob {
            request: 91,
            doc,
            kind: JobKind::Raster,
            path: path.clone(),
        });
        assert!(app.document_busy());

        let _ = app.engine_event(engine::Event::Exported { request: 91, path });

        assert!(app.pending_job.is_none());
        assert!(!app.document_busy());
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|toast| toast.text.starts_with("已导出"))
        );
    }

    #[test]
    fn saves_are_blocked_while_another_document_is_opening() {
        let root =
            std::env::temp_dir().join(format!("folio-app-saving-open-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("document.pdf");
        std::fs::copy(fixture_path(), &path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let (mut app, _) = App::boot(Options {
            file: Some(path.clone()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let opened = app.document().unwrap().id;
        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        assert!(app.edits.dirty());
        app.opening = Some(Opening {
            request: u64::MAX,
            path: root.join("opening.pdf"),
        });

        let _ = app.handle(Message::WindowAction(WindowAction::Close));
        assert!(app.leave_action.is_none());
        assert!(!app.leave_after_save);
        let _ = app.handle(Message::Save);
        let _ = app.handle(Message::SaveTo {
            doc: app.document().unwrap().id,
            serial: app.dialog_serial,
            path: Some(root.join("save-as.pdf")),
        });

        assert!(app.pending_job.is_none());
        assert!(!app.document_busy());
        assert!(app.edits.dirty());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!root.join("save-as.pdf").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn failed_save_keeps_edits_history_and_busy_recovery() {
        use std::os::windows::fs::OpenOptionsExt;

        let root =
            std::env::temp_dir().join(format!("folio-app-save-failure-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("document.pdf");
        std::fs::copy(fixture_path(), &path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let (mut app, _) = App::boot(Options {
            file: Some(path.clone()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let opened = app.document().unwrap().id;
        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        let edited = app.document().unwrap().clone();
        let state = app.edits.current().clone();
        assert!(app.edits.can_undo());

        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let _ = app.handle(Message::Save);
        assert!(app.document_busy());
        settle(&mut app, |app| {
            !app.document_busy()
                && app
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.text.starts_with("保存失败"))
        });
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(app.document().unwrap().id, edited.id);
        assert_eq!(app.edits.current(), &state);
        assert!(app.edits.dirty());
        assert!(app.edits.can_undo());
        assert!(!app.edits.can_redo());

        drop(lock);
        let _ = app.handle(Message::Save);
        settle(&mut app, |app| {
            !app.document_busy()
                && app
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.text.starts_with("已保存"))
        });
        assert!(!app.edits.dirty());
        assert!(!app.edits.can_undo());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn baseline_deleting_current_reader_page_resets_to_first_survivor_and_undo_keeps_it() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let _ = app.update(Message::GoTo(1));
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.viewer_source(1), 1);

        let before_delete = app.document().unwrap().id;
        let _ = app.update(Message::DeletePages);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
        });
        assert_eq!(app.order.as_sources(), &[0, 2]);
        assert_eq!(app.viewer.current_page(), 0);
        assert_eq!(app.viewer_source(0), 0);
        assert_eq!(app.page_input, "1");

        let before_undo = app.document().unwrap().id;
        let _ = app.update(Message::Undo);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_undo)
        });
        assert_eq!(app.order.as_sources(), &[0, 1, 2]);
        assert_eq!(app.viewer.current_page(), 0);
        assert_eq!(app.viewer_source(0), 0);
        assert_eq!(app.page_input, "1");
    }

    #[test]
    fn stale_document_scoped_events_do_not_change_the_current_document() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let current = app.document().unwrap().id;
        let stale = current + 1;
        let cache = app.viewer.cache_report();
        let matches = app.viewer.match_count();
        app.find.searching = true;
        app.show_dialog(dialog::Kind::Compress);
        app.estimate_revision = 7;
        app.pending_edit = Some(PendingEdit {
            request: 77,
            doc: current,
            imported: false,
            previous: app.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
        });

        let _ = app.engine_event(engine::Event::Thumbnail {
            doc: stale,
            page: 0,
            bitmap: engine::Bitmap {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 255],
            },
        });
        let _ = app.engine_event(engine::Event::Text {
            doc: stale,
            page: 0,
            text: Arc::new(engine::PageText::default()),
        });
        let _ = app.engine_event(engine::Event::Matches {
            doc: stale,
            search: app.find.id,
            matches: vec![engine::Match {
                page: 0,
                start: 0,
                rects: Vec::new(),
            }],
        });
        let _ = app.engine_event(engine::Event::SearchDone {
            doc: stale,
            search: app.find.id,
            capped: false,
        });
        let _ = app.engine_event(engine::Event::RasterEstimated {
            doc: stale,
            request: app.estimate_revision,
            bytes: Ok(123),
        });
        let _ = app.engine_event(engine::Event::EditFailed {
            request: 78,
            doc: stale,
            error: "late failure".into(),
        });

        assert_eq!(app.document().unwrap().id, current);
        assert_eq!(app.viewer.cache_report(), cache);
        assert_eq!(app.viewer.match_count(), matches);
        assert!(app.find.searching);
        assert!(app.dialog.as_ref().unwrap().estimate.is_none());
        assert!(app.document_busy());
        assert_eq!(app.pending_edit.as_ref().unwrap().request, 77);
    }

    #[test]
    fn stale_unscoped_open_and_job_events_cannot_take_over_newer_work() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let current = app.document().unwrap().id;
        let requested = PathBuf::from("new-request.pdf");
        app.opening = Some(Opening {
            request: 10,
            path: requested.clone(),
        });
        let _ = app.engine_event(engine::Event::Opened {
            request: 9,
            info: Arc::new(engine::DocInfo {
                id: current + 1,
                path: PathBuf::from("late-old-request.pdf"),
                title: String::new(),
                pages: vec![engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                }],
                outline: Vec::new(),
            }),
        });
        assert_eq!(
            app.opening.as_ref().map(|opening| opening.path.as_path()),
            Some(requested.as_path())
        );
        assert_eq!(app.document().unwrap().id, current);

        app.pending_job = Some(PendingJob {
            request: 20,
            doc: current,
            kind: engine::JobKind::Export,
            path: PathBuf::from("current.md"),
        });
        let _ = app.engine_event(engine::Event::Exported {
            request: 19,
            path: PathBuf::from("late.md"),
        });
        assert!(app.document_busy());
        assert_eq!(app.pending_job.as_ref().unwrap().request, 20);

        app.leave_action = Some(LeaveAction::Close);
        app.leave_after_save = true;
        let _ = app.engine_event(engine::Event::JobFailed {
            request: 18,
            kind: engine::JobKind::Save,
            error: "late failure".into(),
        });
        assert!(app.document_busy());
        assert!(app.leave_action.is_some());
        assert!(app.leave_after_save);
    }

    #[test]
    fn stale_edit_failure_cannot_roll_back_a_retry() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let opened = app.document().unwrap().id;
        let attempt = |app: &mut App, request| {
            let previous = app.edits.clone();
            let mut next = previous.current().clone();
            next.rotate_slots(&[0], 1);
            app.edits.commit(next);
            app.pending_edit = Some(PendingEdit {
                request,
                doc: opened,
                imported: false,
                previous,
                animation: None,
                focus: None,
                selection: Vec::new(),
            });
        };

        attempt(&mut app, 101);
        let _ = app.engine_event(engine::Event::EditFailed {
            request: 101,
            doc: opened,
            error: "first attempt failed".into(),
        });
        assert!(!app.document_busy());
        assert!(!app.edits.dirty());

        attempt(&mut app, 102);
        let _ = app.engine_event(engine::Event::EditFailed {
            request: 101,
            doc: opened,
            error: "duplicate old failure".into(),
        });
        assert_eq!(app.pending_edit.as_ref().unwrap().request, 102);
        assert!(app.document_busy());
        assert!(app.edits.dirty());
    }

    #[test]
    fn wrong_edit_event_family_cannot_complete_the_pending_owner() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let info = app.document().unwrap().clone();
        let order = app.order.as_sources().to_vec();
        app.pending_edit = Some(PendingEdit {
            request: 51,
            doc: info.id,
            imported: false,
            previous: app.edits.clone(),
            animation: None,
            focus: None,
            selection: Vec::new(),
        });

        let _ = app.engine_event(engine::Event::Imported {
            request: 51,
            info: info.clone(),
            first_source: 0,
            count: 1,
            slot: 0,
        });
        assert_eq!(app.pending_edit.as_ref().unwrap().request, 51);
        assert_eq!(app.order.as_sources(), order);

        app.pending_edit.as_mut().unwrap().imported = true;
        let _ = app.engine_event(engine::Event::Edited {
            request: 51,
            info: info.clone(),
        });
        let _ = app.engine_event(engine::Event::EditFailed {
            request: 51,
            doc: info.id + 1,
            error: "wrong document".into(),
        });
        assert_eq!(app.pending_edit.as_ref().unwrap().request, 51);
        assert!(app.document_busy());
        assert_eq!(app.order.as_sources(), order);
    }

    #[test]
    fn stale_file_picker_results_cannot_target_a_new_document() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        let old_doc = app.document().unwrap().id;
        let old_serial = app.dialog_serial;
        let root = std::env::temp_dir().join(format!("folio-stale-picker-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let saved = root.join("stale-save.pdf");
        let extracted = root.join("stale-extract.pdf");
        let second = root.join("second-doc.pdf");
        std::fs::copy(fixture_path(), &second).unwrap();

        let _ = app.handle(Message::Open(Some(second)));
        settle(&mut app, |app| {
            app.opening.is_none() && app.document().is_some_and(|doc| doc.id != old_doc)
        });
        let _ = app.handle(Message::SaveTo {
            doc: old_doc,
            serial: old_serial,
            path: Some(saved.clone()),
        });
        let _ = app.handle(Message::ExtractTo {
            doc: old_doc,
            serial: old_serial,
            path: Some(extracted.clone()),
            pages: vec![0],
        });
        let _ = app.handle(Message::PrintTarget {
            doc: old_doc,
            serial: old_serial,
            target: Once::new(Err("late picker".into())),
        });
        let _ = app.handle(Message::SaveTo {
            doc: app.document().unwrap().id,
            serial: app.dialog_serial + 1,
            path: Some(saved.clone()),
        });

        assert!(app.pending_job.is_none());
        assert!(!app.document_busy());
        assert!(!saved.exists());
        assert!(!extracted.exists());
        assert!(
            app.toast
                .as_ref()
                .is_none_or(|toast| !toast.text.contains("late picker"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edit_animation_maps_rotation_and_deleted_slots() {
        let previous = EditState::identity(5);
        let mut rotated = previous.clone();
        rotated.rotate_slots(&[1], 3);
        let (kind, changes) = edit_changes(&previous, &rotated);
        assert_eq!(kind, EditKind::Rotate);
        assert_eq!(changes, [(1, Some(1), -1)]);

        let mut deleted = previous.clone();
        deleted.delete_slots(&[1, 3]);
        let (kind, changes) = edit_changes(&previous, &deleted);
        assert_eq!(kind, EditKind::Delete);
        assert_eq!(changes, [(1, None, 0), (3, None, 0)]);

        let pages = changes
            .into_iter()
            .map(|(from_slot, to_slot, turns)| PageEditAnimation {
                from_slot,
                to_slot,
                turns,
                snapshot: PageSnapshot {
                    rect: Rectangle::new(Point::ORIGIN, Size::new(100.0, 140.0)),
                    size: engine::PageSize {
                        width: 612.0,
                        height: 792.0,
                    },
                    thumbnail: None,
                    tiles: Vec::new(),
                },
            })
            .collect();
        let reader_rects: Vec<_> = (0..5)
            .map(|slot| {
                Rectangle::new(
                    Point::new(0.0, slot as f32 * 200.0),
                    Size::new(100.0, 140.0),
                )
            })
            .collect();
        let mut animation =
            EditAnimation::new(kind, pages, 5, 0.0, Vec::new(), reader_rects.clone());
        assert_eq!(animation.previous_slot(0), Some(0));
        assert_eq!(animation.previous_slot(1), Some(2));
        assert_eq!(animation.previous_slot(2), Some(4));
        assert_eq!(animation.previous_slot(3), None);

        let target = Rectangle::new(Point::new(0.0, 400.0), Size::new(100.0, 140.0));
        assert_eq!(animation.reader_rect(2, target), reader_rects[4]);
        animation.restart();
        animation.advance(animation.progress.started + Duration::from_millis(120));
        assert_eq!(animation.reader_rect(2, target).y, 600.0);
        animation.advance(animation.progress.started + Duration::from_millis(240));
        assert_eq!(animation.reader_rect(2, target), target);

        let mut rotation = EditAnimation::new(
            EditKind::Rotate,
            Vec::new(),
            5,
            0.0,
            Vec::new(),
            reader_rects,
        );
        rotation.restart();
        rotation.advance(rotation.progress.started + Duration::from_millis(180));
        assert_eq!(rotation.reader_rect(1, target).y, 300.0);
    }

    #[test]
    fn window_border_uses_colorref_channel_order() {
        assert_eq!(
            native_window::window_border_color(Palette::DARK),
            0x0045_4342
        );
        assert_eq!(
            native_window::window_border_color(Palette::LIGHT),
            0x00cd_c9c9
        );
    }

    #[test]
    fn animation_frame_demand_ends_after_the_final_frame() {
        let (mut app, _) = App::boot(Options::default());
        let now = Instant::now();
        assert!(!app.needs_animation_frames(now));

        app.show_dialog(dialog::Kind::Settings);
        let now = app.dialog_motion.started;
        assert!(app.needs_animation_frames(now));
        let _ = app.handle(Message::Animate(now));
        assert!(app.needs_animation_frames(now + Duration::from_millis(199)));
        let _ = app.handle(Message::Animate(now + Duration::from_millis(200)));
        assert_eq!(app.dialog_motion.value, 1.0);
        assert!(!app.needs_animation_frames(now + Duration::from_millis(200)));

        let _ = app.handle(Message::ToolbarHover {
            control: ToolbarControl::Open,
            hovered: true,
        });
        let now = app.toolbar_hover_amount.started;
        assert!(app.needs_animation_frames(now + Duration::from_millis(119)));
        let _ = app.handle(Message::Animate(now + Duration::from_millis(120)));
        assert_eq!(app.toolbar_hover(ToolbarControl::Open), 1.0);
        assert!(
            !app.toolbar_hover_amount
                .is_active(now + Duration::from_millis(120))
        );
    }

    #[test]
    fn local_animation_flags_keep_frames_subscribed_until_cleared() {
        let (mut app, _) = App::boot(Options::default());
        let now = Instant::now();

        app.sidebar_animating = true;
        assert!(app.needs_animation_frames(now));
        app.sidebar_animating = false;
        assert!(!app.needs_animation_frames(now));

        app.organizer_animating = true;
        assert!(app.needs_animation_frames(now));
        app.organizer_animating = false;
        assert!(!app.needs_animation_frames(now));
    }

    #[test]
    fn presentation_repeated_sync_keeps_the_wanted_request_stable() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });

        let _ = app.start_presentation(false);
        let _ = app.update(Message::Viewer(Interaction::PresentationStep(1)));
        let before_sync = app.last_wanted.as_ref().map(|(_, wanted)| {
            (
                wanted.received,
                wanted.tiles.clone(),
                wanted.texts.clone(),
                wanted.thumbnails.clone(),
            )
        });
        app.sync();
        assert_eq!(
            app.last_wanted.as_ref().map(|(_, wanted)| {
                (
                    wanted.received,
                    wanted.tiles.clone(),
                    wanted.texts.clone(),
                    wanted.thumbnails.clone(),
                )
            }),
            before_sync
        );
    }

    #[test]
    fn toolbar_hover_animates_only_the_active_control() {
        let (mut app, _) = App::boot(Options::default());
        let _ = app.handle(Message::ToolbarHover {
            control: ToolbarControl::Open,
            hovered: true,
        });

        let now = Instant::now();
        let _ = app.handle(Message::Animate(now + Duration::from_millis(60)));

        assert!(app.toolbar_hover(ToolbarControl::Open) > 0.0);
        assert!(app.toolbar_hover(ToolbarControl::Open) < 1.0);
        assert_eq!(app.toolbar_hover(ToolbarControl::Search), 0.0);

        let _ = app.handle(Message::ToolbarHover {
            control: ToolbarControl::Open,
            hovered: false,
        });
        let _ = app.handle(Message::Animate(now + Duration::from_millis(180)));

        assert_eq!(app.toolbar_hover(ToolbarControl::Open), 0.0);
    }

    #[cfg(windows)]
    #[test]
    fn native_frame_hit_testing_only_resizes_normal_windows() {
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{
            HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
            HTTOPRIGHT,
        };

        let rect = RECT {
            left: 100,
            top: 100,
            right: 900,
            bottom: 700,
        };
        let hit = |x, y, scale: f32| {
            native_window::frame_hit_test(rect, POINT { x, y }, scale, false, false)
        };

        assert_eq!(hit(500, 110, 1.0), HTCLIENT);
        assert_eq!(hit(500, 100, 1.0), HTTOP);
        assert_eq!(hit(101, 400, 1.0), HTLEFT);
        assert_eq!(hit(899, 400, 1.0), HTRIGHT);
        assert_eq!(hit(500, 699, 1.0), HTBOTTOM);
        assert_eq!(hit(101, 101, 1.0), HTTOPLEFT);
        assert_eq!(hit(110, 105, 1.0), HTTOPLEFT);
        assert_eq!(hit(899, 101, 1.0), HTTOPRIGHT);
        assert_eq!(hit(101, 699, 1.0), HTBOTTOMLEFT);
        assert_eq!(hit(899, 699, 1.0), HTBOTTOMRIGHT);
        assert_eq!(hit(500, 400, 1.0), HTCLIENT);

        for scale in [1.25_f32, 1.5, 2.0] {
            let edge = (6.0 * scale).round() as i32;
            assert_eq!(hit(100 + edge - 1, 400, scale), HTLEFT);
            assert_eq!(hit(100 + edge + 1, 400, scale), HTCLIENT);
            assert_eq!(hit(500, 100 + edge - 1, scale), HTTOP);
            assert_eq!(hit(500, 100 + edge + 1, scale), HTCLIENT);
            for (maximized, presenting) in [(true, false), (false, true), (true, true)] {
                assert_eq!(
                    native_window::frame_hit_test(
                        rect,
                        POINT { x: 101, y: 101 },
                        scale,
                        maximized,
                        presenting,
                    ),
                    HTCLIENT
                );
            }
        }
    }

    #[test]
    fn maximize_icon_changes_only_from_system_state() {
        let (mut app, _) = App::boot(Options::default());
        app.window_maximized = false;

        let _ = app.update(Message::WindowAction(WindowAction::Maximize));
        assert!(!app.window_maximized);

        let _ = app.update(Message::WindowMaximized {
            revision: 0,
            maximized: true,
        });
        assert!(app.window_maximized);

        let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
        assert!(app.window_maximized);

        let _ = app.update(Message::WindowMaximized {
            revision: 0,
            maximized: false,
        });
        assert!(app.window_maximized);

        let _ = app.update(Message::WindowMaximized {
            revision: 1,
            maximized: false,
        });
        assert!(!app.window_maximized);

        let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
        let _ = app.update(Message::WindowMaximized {
            revision: 1,
            maximized: true,
        });
        let _ = app.update(Message::WindowMaximized {
            revision: 2,
            maximized: true,
        });
        assert!(app.window_maximized);

        let _ = app.update(Message::WindowSize(Size::new(1200.0, 800.0)));
        let _ = app.update(Message::WindowMaximized {
            revision: 2,
            maximized: false,
        });
        let _ = app.update(Message::WindowMaximized {
            revision: 3,
            maximized: false,
        });
        assert!(!app.window_maximized);
    }

    #[test]
    fn shows_a_document_given_at_start_up() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            page: Some(2),
            ..Options::default()
        });

        // There is no window, so no layout: the view is the size assumed.
        assert_eq!(
            app.viewer.viewport(),
            ui::page_view_size_for(
                app.chrome_style,
                WINDOW,
                app.motion.sidebar.value,
                app.sidebar.width
            )
        );
        assert!(app.opening.is_some());

        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });

        assert!(app.opening.is_none());
        assert_eq!(app.title(), "Sample Document — Folio Flow");
        assert_eq!(app.viewer.current_page(), 1);
        assert_eq!(app.page_input, "2");
        assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
    }

    #[test]
    fn leaving_pages_clears_its_animation_demand() {
        let (mut app, _) = App::boot(Options::default());
        app.sidebar_animating = true;

        let _ = app.update(Message::ShowTab(sidebar::Tab::Outline));

        assert!(!app.sidebar_animating);
    }

    #[test]
    fn opens_another_document_over_the_first() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| app.document().is_some());

        let first = app.document().map(|doc| doc.id);

        app.viewer.go_to_page(2);
        app.sidebar.show(sidebar::Tab::Outline);

        let second =
            std::env::temp_dir().join(format!("folio-open-second-{}.pdf", std::process::id()));
        std::fs::copy(fixture_path(), &second).unwrap();
        let _ = app.update(Message::Open(Some(second.clone())));

        settle(&mut app, |app| {
            app.opening.is_none()
                && app.document().is_some_and(|doc| Some(doc.id) != first)
                && app.viewer.is_complete()
        });

        // New tab starts from the top and whole.
        assert_eq!(app.viewer.current_page(), 0);
        assert!(app.opening.is_none());
        assert_eq!(app.sidebar.tab, sidebar::Tab::Pages);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn failed_replacement_keeps_the_previous_document_editable_and_savable() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });

        let opened = app.document().unwrap().id;
        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        let previous = app.document().unwrap().clone();
        assert!(app.edits.dirty());
        assert!(app.edits.can_undo());

        let missing = std::env::temp_dir().join(format!(
            "folio-app-failed-switch-{}-missing.pdf",
            std::process::id()
        ));
        let _ = app.update(Message::Open(Some(missing.clone())));
        settle(&mut app, |app| {
            app.opening.is_none()
                && app
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.text.starts_with("无法打开"))
        });

        let current = app.document().unwrap();
        assert_eq!(current.id, previous.id);
        assert_eq!(current.path, previous.path);
        assert_eq!(app.tab_slots.len(), 1);
        assert!(app.edits.dirty());
        assert!(app.edits.can_undo());
        assert!(!app.document_busy());
        assert!(app.pending_edit.is_none());

        let saved = std::env::temp_dir().join(format!(
            "folio-app-failed-switch-{}-saved.pdf",
            std::process::id()
        ));
        let _ = app.handle(Message::SaveTo {
            doc: previous.id,
            serial: app.dialog_serial,
            path: Some(saved.clone()),
        });
        settle(&mut app, |app| {
            !app.document_busy()
                && app
                    .toast
                    .as_ref()
                    .is_some_and(|toast| toast.text.starts_with("已保存"))
        });
        assert!(saved.is_file());
        assert!(!app.edits.dirty());

        let before_rotate = app.document().unwrap().id;
        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_rotate)
        });
        assert!(app.edits.dirty());
        let replacement = app.document().unwrap().id;

        let _ = app.update(Message::Open(Some(fixture_path())));
        settle(&mut app, |app| {
            app.opening.is_none()
                && app
                    .document()
                    .is_some_and(|doc| doc.id != replacement && doc.path == fixture_path())
                && app.viewer.is_complete()
        });
        assert_eq!(app.tab_slots.len(), 2);
        assert!(!app.edits.dirty());
        assert!(!app.edits.can_undo());
        assert!(!app.document_busy());
        let _ = std::fs::remove_file(saved);

        let before_edit = app.document().unwrap().id;
        let _ = app.handle(Message::Rotate(1));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_edit)
        });
        assert!(app.edits.dirty());
    }

    #[test]
    fn organizer_drag_previews_order_and_commits_once_on_release() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let opened = app.document().unwrap().id;
        settle_thumbnails(&mut app);
        let _ = app.update(Message::SetView(ViewMode::Organizer));
        seed_thumbnails(&mut app);

        for (source, slot) in [(0, 2), (0, 1)] {
            let _ = app.update(Message::OrganizerDrag {
                source,
                slot,
                scroll: 0.0,
                commit: false,
            });
            assert_eq!(app.document().unwrap().id, opened);
            assert_eq!(app.edits.current().order.as_sources(), &[0, 1, 2]);
            assert!(!app.document_busy());
            for page in 0..3 {
                assert!(app.viewer.thumbnail(page).is_some());
            }
        }
        assert_eq!(app.order.as_sources(), &[1, 0, 2]);

        let _ = app.update(Message::OrganizerClicked {
            slot: 1,
            modifiers: keyboard::Modifiers::default(),
            double_click: true,
        });
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert_eq!(app.viewer.current_page(), 0);
        assert_eq!(app.viewer_source(0), 0);
        assert_eq!(app.viewer_order.as_sources(), &[0, 1, 2]);
        assert_eq!(app.edits.current().order.as_sources(), &[0, 1, 2]);
        assert_eq!(app.order.as_sources(), &[1, 0, 2]);
        let _ = app.update(Message::SetView(ViewMode::Organizer));

        let _ = app.update(Message::OrganizerDrag {
            source: 0,
            slot: 1,
            scroll: 0.0,
            commit: true,
        });
        assert!(app.document_busy());
        assert_eq!(app.edits.current().order.as_sources(), &[1, 0, 2]);

        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        assert_eq!(app.viewer.page_count(), 3);
        for (slot, source) in [(0, 1), (1, 0), (2, 2)] {
            assert_thumbnail_source(&app, slot, source);
        }
        assert!(
            app.viewer
                .wanted_thumbnails(&[0, 1, 2])
                .thumbnails
                .is_empty()
        );
    }

    #[test]
    fn sidebar_drag_previews_order_and_commits_once_on_release() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        let opened = app.document().unwrap().id;
        settle_thumbnails(&mut app);
        seed_thumbnails(&mut app);

        for (source, slot) in [(0, 2), (0, 1)] {
            let _ = app.update(Message::SidebarPageDrag {
                source,
                slot,
                scroll: 0.0,
                commit: false,
            });
            assert_eq!(app.document().unwrap().id, opened);
            assert_eq!(app.edits.current().order.as_sources(), &[0, 1, 2]);
            assert!(!app.document_busy());
            for page in 0..3 {
                assert!(app.viewer.thumbnail(page).is_some());
            }
        }
        assert_eq!(app.order.as_sources(), &[1, 0, 2]);

        let _ = app.update(Message::SidebarPageDrag {
            source: 0,
            slot: 1,
            scroll: 0.0,
            commit: true,
        });
        assert!(app.document_busy());
        assert_eq!(app.edits.current().order.as_sources(), &[1, 0, 2]);

        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != opened)
        });
        assert_eq!(app.viewer.page_count(), 3);
        for (slot, source) in [(0, 1), (1, 0), (2, 2)] {
            assert_thumbnail_source(&app, slot, source);
        }
        assert!(
            app.viewer
                .wanted_thumbnails(&[0, 1, 2])
                .thumbnails
                .is_empty()
        );
    }

    #[test]
    fn chained_edits_keep_source_identity_for_selection_and_navigation() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| {
            app.document().is_some() && app.viewer.is_complete()
        });
        settle_thumbnails(&mut app);
        seed_thumbnails(&mut app);
        let _ = app.update(Message::SetView(ViewMode::Organizer));

        let before_reorder = app.document().unwrap().id;
        let _ = app.update(Message::OrganizerDrag {
            source: 0,
            slot: 2,
            scroll: 0.0,
            commit: true,
        });
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_reorder)
        });
        assert_eq!(app.order.as_sources(), &[1, 2, 0]);

        let before_delete = app.document().unwrap().id;
        let _ = app.update(Message::DeletePages);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_delete)
        });
        assert_eq!(app.order.as_sources(), &[1, 2]);
        assert_eq!(app.viewer.page_count(), 2);

        let _ = app.update(Message::OrganizerClicked {
            slot: 0,
            modifiers: keyboard::Modifiers::default(),
            double_click: true,
        });
        assert_eq!(app.viewer.current_page(), 0);
        let _ = app.update(Message::SetView(ViewMode::Organizer));

        let before_second_reorder = app.document().unwrap().id;
        let _ = app.update(Message::OrganizerDrag {
            source: 2,
            slot: 0,
            scroll: 0.0,
            commit: true,
        });
        settle(&mut app, |app| {
            !app.document_busy()
                && app
                    .document()
                    .is_some_and(|doc| doc.id != before_second_reorder)
        });
        assert_eq!(app.order.as_sources(), &[2, 1]);
        let _ = app.update(Message::OrganizerClicked {
            slot: 0,
            modifiers: keyboard::Modifiers::default(),
            double_click: false,
        });
        assert_eq!(app.target_slots(), [0]);
        assert_thumbnail_source(&app, 0, 2);
        assert_thumbnail_source(&app, 1, 1);

        let _ = app.update(Message::SidebarPageClicked { source: 2 });
        assert_eq!(app.viewer.current_page(), 0);

        let before_undo = app.document().unwrap().id;
        let _ = app.update(Message::Undo);
        assert!(app.document_busy());
        assert_eq!(app.viewer_order.as_sources(), &[2, 1]);
        assert_eq!(app.edits.current().order.as_sources(), &[1, 2]);
        assert_eq!(app.viewer_source(0), 2);
        assert_eq!(app.viewer_slot(1), Some(1));
        assert_eq!(app.edit_slot(1), Some(0));
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_undo)
        });
        assert_eq!(app.order.as_sources(), &[1, 2]);
        assert_eq!(app.viewer.current_page(), 1);

        let before_redo = app.document().unwrap().id;
        let _ = app.update(Message::Redo);
        settle(&mut app, |app| {
            !app.document_busy() && app.document().is_some_and(|doc| doc.id != before_redo)
        });
        assert_eq!(app.order.as_sources(), &[2, 1]);
        assert_eq!(app.viewer.current_page(), 0);
    }

    #[test]
    fn reports_a_file_it_cannot_open() {
        let (mut app, _) = App::boot(Options {
            file: Some(PathBuf::from("no-such-file.pdf")),
            ..Options::default()
        });

        settle(&mut app, |app| app.toast.is_some());

        let toast = app.toast.as_ref().unwrap();

        assert_eq!(toast.tone, Tone::Error);
        assert!(toast.text.starts_with("无法打开 no-such-file.pdf。"));
        assert!(app.document().is_none() && app.opening.is_none());
    }

    #[test]
    fn follows_a_link_to_its_place() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| app.document().is_some());

        // The second paragraph of the first page is a link to a heading 52pt
        // down the second. Because 52pt is already in the upper portion of the
        // viewport, the jump keeps the page top intact instead of clipping it.
        let link = |app: &App| on_screen(&app.viewer, 0, 100.0, 188.0);

        settle(&mut app, |app| app.viewer.link_at(link(app)).is_some());

        let at = link(&app);
        let _ = app.update(Message::Viewer(Interaction::Clicked { at }));
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);

        assert_eq!(app.viewer.current_page(), 1);
        assert_eq!(app.page_input, "2");

        let page_top = on_screen(&app.viewer, 1, 0.0, 0.0);
        let place = on_screen(&app.viewer, 1, 0.0, 52.0);
        assert!(page_top.y > 0.0 && page_top.y < 30.0, "{page_top:?}");
        assert!(place.y > page_top.y && place.y < 260.0, "{place:?}");

        // A deep anchor further down a tall page still scrolls directly to it.
        app.follow(Target::Page {
            page: 1,
            top: Some(500.0),
        });
        settle_scroll(&mut app);
        let deep = on_screen(&app.viewer, 1, 0.0, 500.0);
        assert!(deep.y > 0.0 && deep.y < 30.0, "{deep:?}");

        app.viewer.select_all();
        assert!(app.viewer.selection().is_some());
        app.follow(Target::Page {
            page: 1,
            top: Some(52.0),
        });
        assert!(app.viewer.selection().is_none());
    }

    #[test]
    fn opens_no_link_but_to_the_web() {
        let (mut app, _) = App::boot(Options::default());

        app.follow(Target::Uri("file:///C:/Windows/System32/calc.exe".into()));

        let toast = app.toast.as_ref().unwrap();

        assert_eq!(toast.tone, Tone::Error);
        assert!(toast.text.contains("网页"), "{}", toast.text);
    }

    #[test]
    fn finds_as_the_query_is_typed() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });

        settle(&mut app, |app| app.document().is_some());

        let _ = app.update(Message::Find);

        for query in ["p", "pa", "paragraph"] {
            let _ = app.update(Message::FindInput(query.into()));
        }

        settle(&mut app, |app| !app.find.searching);

        assert_eq!(app.viewer.match_count(), 2);
        assert_eq!(app.viewer.current_match(), Some(1));
    }

    #[test]
    fn sidebar_resize_clamps_cancels_on_escape_and_resets() {
        let (mut app, _) = App::boot(Options::default());
        app.sidebar.open = true;
        app.motion.sidebar.value = 1.0;
        app.motion.sidebar.target = 1.0;
        app.find.open = true;
        let initial_viewport = ui::page_view_size_for(app.chrome_style, WINDOW, 1.0, None);
        app.viewer.set_viewport(initial_viewport);

        // Preview widens sidebar and narrows reader viewport.
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Begin));
        assert!(app.sidebar_resizing());
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Preview(400.0)));
        assert_eq!(app.sidebar.width, Some(400.0));
        assert_eq!(
            app.viewer.viewport(),
            ui::page_view_size_for(app.chrome_style, WINDOW, 1.0, Some(400.0))
        );
        assert!(app.viewer.viewport().width < initial_viewport.width);

        // Escape cancels the resize and restores width without closing find bar.
        let _ = app.update(Message::Escape);
        assert!(!app.sidebar_resizing());
        assert_eq!(app.sidebar.width, None);
        assert_eq!(app.viewer.viewport(), initial_viewport);
        assert!(app.find.open);

        // Commit clamps to 45% of window width.
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Begin));
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Commit(9999.0)));
        assert!(!app.sidebar_resizing());
        assert_eq!(
            app.sidebar.width,
            Some((WINDOW.width * theme::SIDEBAR_MAX_RATIO).round())
        );

        // Shrinking window clamps effective width without erasing user preference.
        let _ = app.update(Message::WindowSize(Size::new(800.0, 700.0)));
        assert_eq!(
            theme::effective_sidebar_width(app.window_size.width, app.sidebar.width),
            800.0 * theme::SIDEBAR_MAX_RATIO
        );
        let _ = app.update(Message::WindowSize(WINDOW));
        assert_eq!(
            theme::effective_sidebar_width(app.window_size.width, app.sidebar.width),
            (WINDOW.width * theme::SIDEBAR_MAX_RATIO).round()
        );

        // Dragging back near minimum snaps back to responsive default (None).
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Commit(
            theme::SIDEBAR_WIDTH + 0.5,
        )));
        assert_eq!(app.sidebar.width, None);
        assert_eq!(app.viewer.viewport(), initial_viewport);

        // Reset restores default width from a widened state.
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Commit(380.0)));
        assert_eq!(app.sidebar.width, Some(380.0));
        let _ = app.update(Message::SidebarResize(sidebar::Resize::Reset));
        assert_eq!(app.sidebar.width, None);
        assert_eq!(app.viewer.viewport(), initial_viewport);
    }

    #[test]
    fn reader_up_and_down_arrows_step_whole_pages_in_single_and_double_layout() {
        let (mut app, _) = App::boot(Options::default());
        let doc = Arc::new(engine::DocInfo {
            id: 1,
            path: PathBuf::new(),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                5
            ],
            outline: Vec::new(),
        });
        app.order.reset(5);
        app.viewer_order.reset(5);
        app.viewer.set_viewport(Size::new(1000.0, 800.0));
        app.viewer.set_document(doc);

        let press = |app: &mut App, key: Named| {
            let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
                key: Key::Named(key),
                modified_key: Key::Named(key),
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::default(),
                text: None,
                repeat: false,
            }));
        };

        // Single-page layout steps page by page with smooth scroll animation.
        assert_eq!(app.current_page(), 0);
        press(&mut app, Named::ArrowDown);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 1);
        assert_eq!(app.page_input, "2");
        // Rapid consecutive ArrowDown presses retarget across multiple pages mid-flight.
        press(&mut app, Named::ArrowDown);
        assert!(app.viewer.scrolling());
        press(&mut app, Named::ArrowDown);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 3);
        press(&mut app, Named::ArrowUp);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 2);
        press(&mut app, Named::ArrowUp);
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 1);
        assert_eq!(app.page_input, "2");

        // Pressing Down on the last page scrolled partway down does not jump backward.
        app.viewer.go_to_page(4);
        app.viewer.scroll_by(0.0, 120.0);
        let bottom_y = app.viewer.page_rect(4).y;
        press(&mut app, Named::ArrowDown);
        assert!(!app.viewer.scrolling());
        assert_eq!(app.current_page(), 4);
        assert_eq!(app.viewer.page_rect(4).y, bottom_y);

        // Double-page layout steps spread by spread with smooth scroll animation: [0,1] -> [2,3] -> [4].
        app.viewer.set_double_page(true);
        app.viewer.go_to_page(1);
        assert_eq!(app.current_page(), 1);
        press(&mut app, Named::ArrowDown);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 2);
        press(&mut app, Named::ArrowDown);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 4);
        press(&mut app, Named::ArrowUp);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 2);
        press(&mut app, Named::ArrowUp);
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        assert_eq!(app.current_page(), 0);

        // Organizer keeps its own grid focus navigation without starting Reader scroll animation.
        app.set_view(ViewMode::Organizer);
        press(&mut app, Named::ArrowDown);
        assert!(!app.viewer.scrolling());

        // Presentation keeps its own immediate page stepping without Reader scroll animation.
        app.set_view(ViewMode::Reader);
        let _ = app.start_presentation(false);
        assert!(!app.viewer.scrolling());
        press(&mut app, Named::ArrowDown);
        assert!(!app.viewer.scrolling());
        assert_eq!(app.current_page(), 1);
        let _ = app.stop_presentation();
    }

    #[test]
    fn language_switch_updates_toasts_and_views() {
        use iced::theme::Base as _;

        let (mut app, _) = App::boot(Options::default());
        assert_eq!(app.language, Language::Zh);

        let _ = app.update(Message::SetLanguage(Language::En));
        assert_eq!(app.language, Language::En);
        assert_eq!(app.theme().name(), "Folio Flow Dark");

        let _ = app.update(Message::ToggleImmersive);
        assert!(
            app.toast
                .as_ref()
                .unwrap()
                .text
                .contains("Immersive mode on")
        );
        let _ = app.update(Message::ToggleImmersive);
        assert!(
            app.toast
                .as_ref()
                .unwrap()
                .text
                .contains("Immersive mode off")
        );

        app.more_open = true;
        let size = Size::new(1600.0, 900.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings {
                default_font: ui::font(),
                ..iced::Settings::default()
            },
            size,
            app.view(),
        );
        assert!(ui.find("No document open").is_ok());
        assert!(ui.find("Pages").is_ok());
        assert!(ui.find("Bookmarks").is_ok());
        assert!(ui.find("Settings…").is_ok());
        assert!(ui.find("Close Document").is_ok());
        assert!(ui.find("Export…").is_ok());
    }

    #[test]
    fn close_document_menu_item_closes_active_document_without_exiting() {
        let size = Size::new(1360.0, 870.0);

        // 1. With no document open, Close Document is visible in the menu but disabled.
        let (mut app, _) = App::boot(Options::default());
        app.more_open = true;
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                size,
                app.view(),
            );
            assert!(ui.find("关闭当前文档").is_ok());
            ui.click("关闭当前文档").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                !messages
                    .iter()
                    .any(|message| matches!(message, Message::CloseDocument)),
                "disabled menu item must not emit CloseDocument"
            );
        }

        // 2. Open a disposable PDF, verify Close Document emits Message::CloseDocument,
        // closes cleanly, releases the file handle, and allows opening another document.
        let path = std::env::temp_dir().join(format!(
            "folio-close-doc-{}-{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::copy(fixture_path(), &path).unwrap();
        let (mut app, _) = App::boot(Options {
            file: Some(path.clone()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());
        app.more_open = true;
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                size,
                app.view(),
            );
            ui.click("关闭当前文档").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|message| matches!(message, Message::CloseDocument))
            );
        }

        let _ = app.update(Message::CloseDocument);
        assert!(app.document().is_none());
        assert_eq!(app.title(), "Folio Flow");
        assert!(!app.more_open);
        assert!(app.page_input.is_empty());

        // Worker drops the PDFium session so the file can be removed on Windows.
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::remove_file(&path).is_err() {
            assert!(
                Instant::now() < deadline,
                "closing document should release underlying PDF file handle"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // 3. Can open another document after closing, and unsaved edits prompt before closing.
        let _ = app.update(Message::Open(Some(fixture_path())));
        settle(&mut app, |app| app.document().is_some());
        let _ = app.update(Message::Rotate(1));
        settle(&mut app, |app| !app.document_busy() && app.edits.dirty());

        let _ = app.update(Message::CloseDocument);
        assert!(app.document().is_some());
        assert_eq!(
            app.dialog.as_ref().map(|dialog| dialog.kind),
            Some(dialog::Kind::Leave)
        );
        let _ = app.update(Message::LeaveChoice(LeaveChoice::Discard));
        assert!(app.document().is_none());
        assert!(!app.edits.dirty());
    }

    #[test]
    fn internal_link_jump_supports_back_forward_shortcuts_and_capsule() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            ..Options::default()
        });
        settle(&mut app, |app| app.document().is_some());

        assert!(!app.can_navigate_back());
        assert!(!app.can_navigate_forward());

        // Start part-way down page 1, then follow an internal link to page 2.
        app.viewer.go_to(0, Some(90.0));
        let origin = app.viewer.reading_position();
        app.follow(Target::Page {
            page: 1,
            top: Some(52.0),
        });
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        let jumped = app.viewer.reading_position();
        assert_eq!(jumped.page, 1);
        assert!(app.can_navigate_back());
        assert_eq!(app.navigation_back_page(), Some(0));
        assert!(!app.can_navigate_forward());

        // Mouse side buttons map to NavigateBack / NavigateForward.
        let back_mouse = window_event(
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Back)),
            iced::event::Status::Ignored,
            window::Id::unique(),
        );
        assert!(matches!(back_mouse, Some(Message::NavigateBack)));
        let fwd_mouse = window_event(
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                iced::mouse::Button::Forward,
            )),
            iced::event::Status::Ignored,
            window::Id::unique(),
        );
        assert!(matches!(fwd_mouse, Some(Message::NavigateForward)));

        // Bottom-right capsule: clicking enabled Back button emits NavigateBack,
        // and clicking disabled Forward button does not leak to Viewer.
        {
            let size = Size::new(1360.0, 870.0);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                size,
                app.view(),
            );
            // Capsule is right-aligned with the top-right toolbar (`right = edge`,
            // `bottom = edge`, width 74, height 40).
            let edge = theme::edge_for(app.chrome_style, size.width);
            let back_x = size.width - edge - 74.0 + 6.0 + 15.0;
            let forward_x = back_x + 32.0;
            let capsule_y = size.height - edge - 20.0;
            let press =
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left));
            let release = iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            ));
            ui.point_at(Point::new(forward_x, capsule_y));
            ui.simulate([press.clone(), release.clone()]);
            ui.point_at(Point::new(back_x, capsule_y));
            ui.simulate([press, release]);
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|message| matches!(message, Message::NavigateBack)),
                "expected NavigateBack from bottom-right capsule"
            );
            assert!(
                !messages
                    .iter()
                    .any(|message| matches!(message, Message::Viewer(_))),
                "disabled Forward button click should not leak to Viewer"
            );
        }

        // Alt+Left goes back smoothly to the exact origin page & offset.
        let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
            key: Key::Named(Named::ArrowLeft),
            modified_key: Key::Named(Named::ArrowLeft),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowLeft),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::ALT,
            text: None,
            repeat: false,
        }));
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        let returned = app.viewer.reading_position();
        assert_eq!(returned.page, origin.page);
        assert!((returned.top - origin.top).abs() < 2.0);
        assert!(!app.can_navigate_back());
        assert!(app.can_navigate_forward());
        assert_eq!(app.navigation_forward_page(), Some(1));

        // Ignored in Organizer mode.
        app.set_view(ViewMode::Organizer);
        let _ = app.update(Message::NavigateForward);
        assert!(app.can_navigate_forward());

        // Works again in Reader mode (and in immersive mode) with smooth scroll animation.
        app.set_view(ViewMode::Reader);
        app.immersive = true;
        let _ = app.update(Message::Key(keyboard::Event::KeyPressed {
            key: Key::Named(Named::ArrowRight),
            modified_key: Key::Named(Named::ArrowRight),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowRight),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::ALT,
            text: None,
            repeat: false,
        }));
        assert!(app.viewer.scrolling());
        settle_scroll(&mut app);
        let forward = app.viewer.reading_position();
        assert_eq!(forward.page, jumped.page);
        assert!((forward.top - jumped.top).abs() < 2.0);
        assert!(app.can_navigate_back());
        assert!(!app.can_navigate_forward());

        // Closing the document clears navigation history.
        let _ = app.update(Message::CloseDocument);
        assert!(!app.can_navigate_back());
        assert!(!app.can_navigate_forward());
    }

    #[test]
    fn system_theme_option_follows_os_changes_only_when_selected() {
        let (mut app, _) = App::boot(Options::default());
        assert_eq!(app.theme_mode, ThemeMode::Dark);
        assert!(app.palette.is_dark);

        // Open Settings and verify "系统" button emits SetTheme(ThemeMode::System).
        let _ = app.update(Message::ShowSettings);
        app.dialog_motion = Tween::new(1.0);
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                Size::new(1000.0, 760.0),
                app.view(),
            );
            assert!(ui.find("浅色").is_ok());
            assert!(ui.find("深色").is_ok());
            ui.click("系统").unwrap();
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                messages
                    .iter()
                    .any(|message| matches!(message, Message::SetTheme(ThemeMode::System)))
            );
        }

        // Switching to System tracks OS theme changes in both directions.
        let _ = app.update(Message::SetTheme(ThemeMode::System));
        assert_eq!(app.theme_mode, ThemeMode::System);
        let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Light));
        assert!(!app.palette.is_dark);
        let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
        assert!(app.palette.is_dark);

        // Pinning to Light ignores subsequent OS Dark events, then re-selecting System picks up Dark.
        let _ = app.update(Message::SetTheme(ThemeMode::Light));
        assert!(!app.palette.is_dark);
        let _ = app.update(Message::SystemThemeChanged(iced::theme::Mode::Dark));
        assert!(!app.palette.is_dark);
        let _ = app.update(Message::SetTheme(ThemeMode::System));
        assert!(app.palette.is_dark);

        // English settings also render the System option.
        let _ = app.update(Message::SetLanguage(Language::En));
        {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings {
                    default_font: ui::font(),
                    ..iced::Settings::default()
                },
                Size::new(1000.0, 760.0),
                app.view(),
            );
            assert!(ui.find("Light").is_ok());
            assert!(ui.find("Dark").is_ok());
            assert!(ui.find("System").is_ok());
        }
    }

    #[test]
    fn opened_primes_tile_budget_before_batched_prefetch_tiles() {
        let doc = Arc::new(DocInfo {
            id: 1,
            path: PathBuf::from("startup-plan.pdf"),
            title: String::new(),
            pages: vec![
                engine::PageSize {
                    width: 1191.0,
                    height: 670.0,
                };
                10
            ],
            outline: Vec::new(),
        });

        // Precompute the exact tile set `plan()` renders at 1.75x DPI (> 8 MiB)
        // on a separate app so the app under test receives `Opened` + tiles in
        // one uninterrupted `drain()`-style batch without calling `wanted()`.
        let tiles = {
            let (mut probe, _) = App::boot(Options {
                scale_factor: Some(1.75),
                ..Options::default()
            });
            probe.opening = Some(Opening {
                request: 1,
                path: doc.path.clone(),
            });
            let _ = probe.engine_event(engine::Event::Opened {
                request: 1,
                info: Arc::clone(&doc),
            });
            probe.viewer.wanted(0..0).tiles
        };
        let tile_bytes = (engine::TILE as usize) * (engine::TILE as usize) * 4;
        assert!(
            tiles.len() * tile_bytes > 8 * 1024 * 1024,
            "expected startup tile batch to exceed the 8 MiB floor, got {} tiles",
            tiles.len()
        );

        let (mut app, _) = App::boot(Options {
            scale_factor: Some(1.75),
            ..Options::default()
        });
        app.opening = Some(Opening {
            request: 1,
            path: doc.path.clone(),
        });
        let _ = app.engine_event(engine::Event::Opened {
            request: 1,
            info: Arc::clone(&doc),
        });
        for key in tiles {
            let _ = app.engine_event(engine::Event::Tile {
                doc: doc.id,
                key,
                bitmap: engine::Bitmap {
                    width: engine::TILE,
                    height: engine::TILE,
                    rgba: vec![0; tile_bytes],
                },
            });
        }
        app.sync();

        assert!(
            app.viewer.is_complete(),
            "prefetch tiles in the initial drain batch must not evict visible page-0 tiles"
        );
        assert!(app.viewer.wanted(0..0).tiles.is_empty());
    }

    #[test]
    fn frame_mark_flushes_ready_opening_document_before_first_draw() {
        let size = Size::new(1360.0, 870.0);
        let redraw = || iced::Event::Window(window::Event::RedrawRequested(Instant::now()));

        // Empty launch (not opening): never flushes engine on redraw.
        let (mut app, _) = App::boot(Options::default());
        {
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            ui.simulate([redraw()]);
            let engine_msgs = ui
                .into_messages()
                .filter(|m| matches!(m, Message::Engine))
                .count();
            assert_eq!(engine_msgs, 0);
        }

        // Opening in progress, but engine has no events queued yet: do not stall.
        app.opening = Some(Opening {
            request: 1,
            path: PathBuf::from("slow.pdf"),
        });
        app.pending.store(false, Ordering::SeqCst);
        {
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            ui.simulate([redraw()]);
            let engine_msgs = ui
                .into_messages()
                .filter(|m| matches!(m, Message::Engine))
                .count();
            assert_eq!(engine_msgs, 0);
        }

        // Opening document already has queued engine events: flush once before Frame 1 draws.
        app.pending.store(true, Ordering::SeqCst);
        {
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
            ui.simulate([redraw(), redraw()]);
            let engine_msgs = ui
                .into_messages()
                .filter(|m| matches!(m, Message::Engine))
                .count();
            assert_eq!(engine_msgs, 1);
        }
    }

    #[test]
    fn initial_window_show_runs_once_with_theme_canvas_color() {
        let (mut app, _) = App::boot(Options::default());
        app.window_shown = false;

        assert_ne!(
            native_window::window_canvas_color(Palette::DARK),
            native_window::window_canvas_color(Palette::LIGHT)
        );

        let _ = app.update(Message::WindowSize(Size::new(1360.0, 870.0)));
        assert!(app.window_shown);

        let _ = app.update(Message::ScaleFactor(1.75));
        assert!(app.window_shown);
    }

    #[test]
    fn annotation_dirty_leave_prompt_save_reopen_and_raster_export_respect_eye_toggle() {
        let root =
            std::env::temp_dir().join(format!("folio-app-ann-stage3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pdf_path = root.join("annotated.pdf");
        std::fs::copy(fixture_path(), &pdf_path).unwrap();

        let (mut app, _) = App::boot(Options {
            file: Some(pdf_path.clone()),
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert!(!app.is_dirty());

        // Enter annotation mode, draw a filled red rectangle on page 0.
        let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
        let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
            ToolId::Rect,
        )));
        let _ = app.update(Message::Annotation(AnnotationMessage::ToggleFill(true)));
        let _ = app.update(Message::Annotation(AnnotationMessage::SetColorFor {
            target: crate::annotation::color::ColorTarget::Fill,
            rgba: [1.0, 0.0, 0.0, 1.0],
        }));

        let hit0 = make_page_hit(
            0,
            Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
            0,
            Size::new(612.0, 792.0),
            Point::new(80.0, 80.0),
        );
        let hit1 = make_page_hit(
            0,
            Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
            0,
            Size::new(612.0, 792.0),
            Point::new(360.0, 320.0),
        );
        assert!(app.annotation.pointer_down(hit0, false).consumed);
        app.annotation
            .pointer_drag(hit1.point_vis, hit1.transform, PointerMods::default());
        assert!(app.annotation.pointer_up().recorded_edit);
        app.record_annotation_undo();

        // Annotation-only edit marks App dirty even when page edits are clean.
        assert!(!app.edits.dirty());
        assert!(app.is_dirty());
        assert!(app.title().starts_with("● "));

        // Trying to close the dirty annotated document shows the unsaved Leave dialog; choosing Save persists!
        let _ = app.update(Message::CloseDocument);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);
        let _ = app.update(Message::LeaveChoice(LeaveChoice::Save));
        settle(&mut app, |a| !a.document_busy() && a.document().is_none());
        assert!(!app.is_dirty());

        // Reopen the saved PDF: lossless annotations load automatically via AnnotationsLoaded!
        app.open(pdf_path.clone());
        settle(&mut app, |a| {
            a.opening.is_none()
                && a.document().is_some_and(|d| d.path == pdf_path)
                && a.annotation.total_count() == 1
        });
        assert_eq!(app.annotation.total_count(), 1);
        assert!(app.annotation.visible);
        assert!(!app.is_dirty());

        // Raster PNG export with Eye ON vs Eye OFF produces different pixels!
        let settings = crate::engine::raster::Settings {
            format: crate::engine::raster::Format::Png,
            dpi: 72.0,
            quality: 90,
        };
        let out_visible = root.join("export_visible");
        let snap_vis = app.annotation_export_snapshot();
        let req_vis = app.engine.export_raster_with_annotations(
            out_visible.clone(),
            settings,
            Some(vec![0]),
            Some(snap_vis),
        );
        app.pending_job = Some(PendingJob {
            request: req_vis,
            doc: app.document().unwrap().id,
            kind: JobKind::Raster,
            path: out_visible.clone(),
        });
        settle(&mut app, |a| !a.document_busy());

        // Toggle Eye OFF and export again.
        let _ = app.update(Message::Annotation(AnnotationMessage::ToggleVisible));
        assert!(!app.annotation.visible);
        let out_hidden = root.join("export_hidden");
        let snap_hid = app.annotation_export_snapshot();
        let req_hid = app.engine.export_raster_with_annotations(
            out_hidden.clone(),
            settings,
            Some(vec![0]),
            Some(snap_hid),
        );
        app.pending_job = Some(PendingJob {
            request: req_hid,
            doc: app.document().unwrap().id,
            kind: JobKind::Raster,
            path: out_hidden.clone(),
        });
        settle(&mut app, |a| !a.document_busy());

        let vis_png = std::fs::read_dir(&out_visible)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let hid_png = std::fs::read_dir(&out_hidden)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let vis_bytes = std::fs::read(vis_png).unwrap();
        let hid_bytes = std::fs::read(hid_png).unwrap();
        assert_ne!(
            vis_bytes, hid_bytes,
            "PNG export with Eye ON must burn visible annotations differently from Eye OFF"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_window_opens_document_via_welcome_button_dialog_recent_and_drop() {
        for chrome in [theme::ChromeStyle::Windows, theme::ChromeStyle::MacOs] {
            let (mut app, _) = App::boot(Options {
                chrome: Some(chrome),
                ..Options::default()
            });
            assert!(app.document().is_none());
            assert!(!app.annotation.is_dirty());
            assert!(!app.is_dirty());

            // 1. Welcome screen primary button is reachable and emits `Message::OpenDialog`.
            {
                let mut ui = iced_test::Simulator::with_size(
                    iced::Settings {
                        default_font: ui::font(),
                        ..iced::Settings::default()
                    },
                    WINDOW,
                    app.view(),
                );
                ui.click("打开 PDF 或图片").unwrap();
                let msgs: Vec<_> = ui.into_messages().collect();
                assert!(msgs.iter().any(|m| matches!(m, Message::OpenDialog)));
            }

            // 2. Picking a file (`Message::Open(Some(..))`) from an empty window opens cleanly
            //    without being swallowed by `request_leave`.
            let _ = app.update(Message::Open(Some(fixture_path())));
            assert!(app.dialog.is_none());
            assert!(app.opening.is_some());
            settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
            assert_eq!(app.viewer.page_count(), 3);
            assert!(!app.is_dirty());

            // 3. Close document -> return to empty welcome state -> open via File Drop.
            let _ = app.update(Message::CloseDocument);
            assert!(app.document().is_none());
            assert!(!app.is_dirty());

            let _ = app.update(Message::DropAt {
                path: fixture_path(),
                point: Some(Point::new(680.0, 420.0)),
            });
            settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
            assert_eq!(app.viewer.page_count(), 3);

            // 4. Close again -> open via `Message::OpenRecent`.
            let _ = app.update(Message::CloseDocument);
            assert!(app.document().is_none());
            assert!(!app.is_dirty());
            let _ = app.update(Message::OpenRecent(fixture_path()));
            settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
            assert_eq!(app.viewer.page_count(), 3);
        }
    }

    #[test]
    fn unified_undo_timeline_stays_synced_with_coalesced_sliders_nudges_and_page_edits() {
        let (mut app, _) = App::boot(Options {
            file: Some(fixture_path()),
            sidebar: Some("hidden".into()),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());

        // 1. Draw a rectangle on page 0.
        let _ = app.update(Message::Annotation(AnnotationMessage::ToggleMode));
        let _ = app.update(Message::Annotation(AnnotationMessage::SelectTool(
            ToolId::Rect,
        )));
        let hit0 = make_page_hit(
            0,
            Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
            0,
            Size::new(612.0, 792.0),
            Point::new(80.0, 80.0),
        );
        let hit1 = make_page_hit(
            0,
            Rectangle::new(Point::ORIGIN, Size::new(600.0, 800.0)),
            0,
            Size::new(612.0, 792.0),
            Point::new(300.0, 260.0),
        );
        assert!(app.annotation.pointer_down(hit0, false).consumed);
        app.annotation
            .pointer_drag(hit1.point_vis, hit1.transform, PointerMods::default());
        assert!(app.annotation.pointer_up().recorded_edit);
        app.record_annotation_undo();
        assert_eq!(app.undo_timeline.len(), 1);

        // 2. Drag StrokeWidth slider across 8 ticks -> App::undo_timeline grows by only 1!
        for w in [3.0, 4.0, 5.5, 7.0, 8.5, 9.5, 11.0, 12.0] {
            let _ = app.update(Message::Annotation(AnnotationMessage::SetStrokeWidth(w)));
        }
        assert_eq!(app.undo_timeline.len(), 2);
        assert!(
            (app.annotation
                .selected_annotation()
                .unwrap()
                .style
                .stroke_width
                - 12.0)
                .abs()
                < 1e-6
        );

        // 3. Rotate page 0, Undo while busy (guarded without corrupting timeline!), settle,
        //    then Undo that page rotation and drag Opacity: PageEdit redo stack must clear symmetrically.
        let _ = app.update(Message::Rotate(1));
        assert_eq!(app.undo_timeline.len(), 3);
        // Pressing Undo while engine edit is still in-flight preserves the timeline entry cleanly!
        let _ = app.update(Message::Undo);
        assert_eq!(app.undo_timeline.len(), 3);
        assert!(app.redo_timeline.is_empty());

        settle(&mut app, |a| !a.document_busy());
        let _ = app.update(Message::Undo);
        settle(&mut app, |a| !a.document_busy());
        assert!(app.edits.can_redo());
        assert!(app.can_redo());

        for op in [0.85, 0.7, 0.55, 0.4] {
            let _ = app.update(Message::Annotation(AnnotationMessage::SetOpacity(op)));
        }
        assert!(!app.edits.can_redo());
        assert!(!app.can_redo());
        assert_eq!(app.undo_timeline.len(), 3);

        // 4. Three Undos cleanly revert: Opacity drag -> StrokeWidth drag -> Creation!
        let _ = app.update(Message::Undo);
        assert!((app.annotation.selected_annotation().unwrap().style.opacity - 1.0).abs() < 1e-6);
        assert!(
            (app.annotation
                .selected_annotation()
                .unwrap()
                .style
                .stroke_width
                - 12.0)
                .abs()
                < 1e-6
        );

        let _ = app.update(Message::Undo);
        assert!(
            (app.annotation
                .selected_annotation()
                .unwrap()
                .style
                .stroke_width
                - crate::annotation::model::AnnotationStyle::default_shape().stroke_width)
                .abs()
                < 1e-6
        );

        let _ = app.update(Message::Undo);
        assert!(!app.annotation.has_any_annotations());
        assert!(!app.is_dirty());
    }

    #[test]
    fn multi_tab_open_dedup_switch_preserve_state_and_dirty_close_protection() {
        let root = std::env::temp_dir().join(format!("folio-multitab-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let doc_a = root.join("doc-a.pdf");
        let doc_b = root.join("doc-b.pdf");
        std::fs::copy(fixture_path(), &doc_a).unwrap();
        std::fs::copy(fixture_path(), &doc_b).unwrap();

        let (mut app, _) = App::boot(Options {
            file: Some(doc_a.clone()),
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());

        // Single document: 1 tab slot, tab bar hidden (`secondary_toolbar_height == 0.0`).
        assert_eq!(app.tab_entries().len(), 1);
        assert_eq!(app.secondary_toolbar_height(), 0.0);

        // Navigate to page 2 and make an edit on doc A.
        app.viewer.go_to_page(2);
        let _ = app.update(Message::Rotate(1));
        settle(&mut app, |a| !a.document_busy());
        assert!(app.is_dirty());

        // Open doc B -> opens in a 2nd tab without losing doc A's unsaved edit!
        let _ = app.update(Message::Open(Some(doc_b.clone())));
        settle(&mut app, |a| {
            a.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
        });
        assert_eq!(app.tab_entries().len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.secondary_toolbar_height(), theme::TAB_BAR_HEIGHT);
        assert!(!app.is_dirty());
        assert!(app.tab_entries()[0].dirty);
        assert!(!app.tab_entries()[1].dirty);

        // Opening doc A again deduplicates and switches straight back to tab 0,
        // preserving page 2 and unsaved edit without reloading!
        let _ = app.update(Message::Open(Some(doc_a.clone())));
        assert_eq!(app.tab_entries().len(), 2);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.document().unwrap().path, doc_a);
        assert_eq!(app.viewer.current_page(), 2);
        assert!(app.is_dirty());

        // StepTab cycles cleanly to tab 1.
        let _ = app.update(Message::StepTab(1));
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.document().unwrap().path, doc_b);

        // Closing dormant dirty tab 0 switches to tab 0 and prompts Kind::Leave!
        let _ = app.update(Message::CloseTab(0));
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.dialog.as_ref().unwrap().kind, dialog::Kind::Leave);

        // Choosing Discard closes tab 0 and activates tab 1 (single tab -> bar hides!).
        let _ = app.update(Message::LeaveChoice(LeaveChoice::Discard));
        assert_eq!(app.tab_entries().len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.document().unwrap().path, doc_b);
        assert_eq!(app.secondary_toolbar_height(), 0.0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tab_drag_tear_off_and_drag_back_cancel_animate_remaining_tab_width() {
        let root = std::env::temp_dir().join(format!("folio-tab-drag-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let doc_a = root.join("alpha.pdf");
        let doc_b = root.join("beta.pdf");
        std::fs::copy(fixture_path(), &doc_a).unwrap();
        std::fs::copy(fixture_path(), &doc_b).unwrap();

        let (mut app, _) = App::boot(Options {
            file: Some(doc_a.clone()),
            extra_files: vec![doc_b.clone()],
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert_eq!(app.tab_entries().len(), 2);
        assert_eq!(app.secondary_toolbar_height(), theme::TAB_BAR_HEIGHT);

        let rect = ui::tabs::bar_rect(&app, app.window_size.width);
        let inside = Point::new(rect.x + rect.width * 0.75, rect.y + rect.height * 0.5);
        let outside = Point::new(inside.x, rect.y + rect.height + TAB_DETACH_DISTANCE + 24.0);

        // 1. Press tab 1 and drag outside the tab bar -> enters detached preview and
        //    shrinks tab 1's width weight toward 0.0 so tab 0 expands to full width.
        let _ = app.update(Message::TabPress(1));
        let _ = app.update(Message::TabDragMove(inside));
        let _ = app.update(Message::TabDragMove(outside));
        assert!(app.tab_drag.is_some_and(|d| d.detached));
        assert_eq!(app.tab_slots[1].width.to, 0.0);

        let after_detach = Instant::now() + TAB_DETACH_ANIMATION + Duration::from_millis(20);
        let _ = app.update(Message::Animate(after_detach));
        assert!(app.tab_slots[1].width.value <= 0.01);
        assert_eq!(app.tab_slots[0].width.value, 1.0);
        assert!((app.tab_drag.unwrap().detach_morph.value - 1.0).abs() < 0.01);
        // Before release, the 2-tab bar is still present with tab 0 expanded.
        assert_eq!(app.tab_slots.len(), 2);

        // 2. Drag back into the tab bar without releasing -> cancels tear-off and
        //    restores tab 1's width weight toward 1.0 so tab 0 shrinks back to make room.
        let _ = app.update(Message::TabDragMove(inside));
        assert!(app.tab_drag.is_some_and(|d| !d.detached));
        assert_eq!(app.tab_slots[1].width.to, 1.0);

        let after_reattach = Instant::now() + TAB_DETACH_ANIMATION + Duration::from_millis(20);
        let _ = app.update(Message::Animate(after_reattach));
        assert!((app.tab_slots[1].width.value - 1.0).abs() < 0.01);
        assert!(app.tab_drag.unwrap().detach_morph.value <= 0.01);

        // Release inside -> stays 2 tabs.
        let _ = app.update(Message::TabDragRelease);
        assert!(app.tab_drag.is_none());
        assert_eq!(app.tab_slots.len(), 2);

        // 3. Drag outside again and release -> detaches tab 1 into a new window and
        //    collapses the original window back to a single tab (hiding the tab bar).
        let _ = app.update(Message::TabPress(1));
        let _ = app.update(Message::TabDragMove(inside));
        let _ = app.update(Message::TabDragMove(outside));
        let _ = app.update(Message::TabDragRelease);
        assert!(app.tab_drag.is_none());
        assert_eq!(app.tab_slots.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.document().unwrap().path, doc_a);
        assert_eq!(app.secondary_toolbar_height(), 0.0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multi_file_drop_opens_first_active_and_rest_in_background_without_flicker() {
        let root =
            std::env::temp_dir().join(format!("folio-multidrop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let doc_a = root.join("one.pdf");
        let doc_b = root.join("two.pdf");
        let doc_c = root.join("three.pdf");
        std::fs::copy(fixture_path(), &doc_a).unwrap();
        std::fs::copy(fixture_path(), &doc_b).unwrap();
        std::fs::copy(fixture_path(), &doc_c).unwrap();

        let (mut app, _) = App::boot(Options {
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        let canvas = Point::new(800.0, 420.0);

        // Drop three files simultaneously onto the canvas.
        let _ = app.update(Message::DropAt {
            path: doc_a.clone(),
            point: Some(canvas),
        });
        let _ = app.update(Message::DropAt {
            path: doc_b.clone(),
            point: Some(canvas),
        });
        let _ = app.update(Message::DropAt {
            path: doc_c.clone(),
            point: Some(canvas),
        });

        // All three tabs are registered immediately; only the first is active (no rapid flicker).
        assert_eq!(app.tab_entries().len(), 3);
        assert_eq!(app.active_tab, 0);
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert_eq!(app.document().unwrap().path, doc_a);

        // Switching to background tab 2 immediately displays doc_c once settled.
        let _ = app.update(Message::TabPress(2));
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert_eq!(app.active_tab, 2);
        assert_eq!(app.document().unwrap().path, doc_c);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_in_tabs_toggle_controls_external_open_tab_vs_separate_window() {
        let root =
            std::env::temp_dir().join(format!("folio-open-tabs-pref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let doc_a = root.join("a.pdf");
        let doc_b = root.join("b.pdf");
        let doc_c = root.join("c.pdf");
        std::fs::copy(fixture_path(), &doc_a).unwrap();
        std::fs::copy(fixture_path(), &doc_b).unwrap();
        std::fs::copy(fixture_path(), &doc_c).unwrap();

        let (mut app, _) = App::boot(Options {
            file: Some(doc_a.clone()),
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert!(app.open_in_tabs);

        // With open_in_tabs = true: external open adds a tab in the current window.
        let _ = app.update(Message::OpenExternal(doc_b.clone()));
        settle(&mut app, |a| {
            a.opening.is_none() && a.document().is_some_and(|d| d.path == doc_b)
        });
        assert_eq!(app.tab_entries().len(), 2);

        // Toggle open_in_tabs -> false: external open does NOT add a 3rd tab to this window.
        let _ = app.update(Message::ToggleOpenInTabs);
        assert!(!app.open_in_tabs);
        let _ = app.update(Message::OpenExternal(doc_c.clone()));
        assert_eq!(app.tab_entries().len(), 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tab_drag_reorders_tabs_inside_bar_and_preserves_active_tab() {
        let root = std::env::temp_dir().join(format!("folio-tab-reorder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let doc_a = root.join("one.pdf");
        let doc_b = root.join("two.pdf");
        let doc_c = root.join("three.pdf");
        std::fs::copy(fixture_path(), &doc_a).unwrap();
        std::fs::copy(fixture_path(), &doc_b).unwrap();
        std::fs::copy(fixture_path(), &doc_c).unwrap();

        let (mut app, _) = App::boot(Options {
            file: Some(doc_a.clone()),
            extra_files: vec![doc_b.clone(), doc_c.clone()],
            chrome: Some(theme::ChromeStyle::MacOs),
            ..Options::default()
        });
        settle(&mut app, |a| a.opening.is_none() && a.document().is_some());
        assert_eq!(app.tab_entries().len(), 3);
        assert_eq!(app.tab_entries()[0].title, "one.pdf");
        assert_eq!(app.tab_entries()[1].title, "two.pdf");
        assert_eq!(app.tab_entries()[2].title, "three.pdf");

        let rect = ui::tabs::bar_rect(&app, app.window_size.width);
        let slot0 = Point::new(rect.x + rect.width * 0.16, rect.y + rect.height * 0.5);
        let slot2 = Point::new(rect.x + rect.width * 0.84, rect.y + rect.height * 0.5);

        // Drag tab 0 ("one.pdf") horizontally inside the bar to slot 2.
        let _ = app.update(Message::TabPress(0));
        let _ = app.update(Message::TabDragMove(slot0));
        let _ = app.update(Message::TabDragMove(slot2));
        // Displaced tabs get a positive FLIP slide_x offset that animates smoothly to 0.
        assert!(app.tab_entries()[0].slide_x > 1.0);
        assert!(app.tab_entries()[1].slide_x > 1.0);
        let _ = app.update(Message::TabDragRelease);

        let settled = Instant::now() + TAB_REORDER_ANIMATION + Duration::from_millis(20);
        let _ = app.update(Message::Animate(settled));
        assert!(app.tab_entries().iter().all(|e| e.slide_x.abs() < 0.01));

        assert_eq!(app.tab_entries()[0].title, "two.pdf");
        assert_eq!(app.tab_entries()[1].title, "three.pdf");
        assert_eq!(app.tab_entries()[2].title, "one.pdf");
        assert_eq!(app.active_tab, 2);
        assert_eq!(app.document().unwrap().path, doc_a);

        let _ = std::fs::remove_dir_all(&root);
    }
}
