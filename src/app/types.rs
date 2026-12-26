//! Application message enum, CLI options, transient state structs, and edit animations.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use iced::advanced::image as iced_image;
use iced::keyboard;
use iced::widget::canvas;
use iced::window;
use iced::{Point, Rectangle, Size, Vector};

use crate::annotation::AnnotationMessage;
use crate::engine::JobKind;
use crate::engine::print;
use crate::i18n::Language;
use crate::motion::Tween;
use crate::preferences::{AccentStyle, FontRendering, LeftButtonHabit, ThemeMode, WheelBehavior};
use crate::ui::order::EditHistory;
use crate::ui::theme;
use crate::ui::viewer::{Fit, Interaction, PageSnapshot};

use super::{macos_menu, tabs::TabId};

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
pub(super) enum UndoEntry {
    PageEdit,
    Annotation,
    Bookmark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Reader,
    Organizer,
}

#[derive(Debug, Clone, Copy)]
pub enum WindowAction {
    ToggleAlwaysOnTop,
    Minimize,
    Maximize,
    Close,
}

#[derive(Debug, Clone)]
pub(super) enum LeaveAction {
    CloseDocument,
    CloseTab(TabId),
    Close,
}

pub(crate) struct Opening {
    pub(super) request: u64,
    pub(super) path: PathBuf,
}

pub(super) struct PendingEdit {
    pub(super) request: u64,
    pub(super) doc: u64,
    pub(super) imported: bool,
    pub(super) previous: EditHistory,
    pub(super) animation: Option<EditAnimation>,
    pub(super) focus: Option<u32>,
    pub(super) selection: Vec<u32>,
    /// Crops to record when this import is a page split. `first` replaces the
    /// original source; `second` is applied to the inserted source.
    pub(super) split: Option<PendingSplit>,
}

#[derive(Debug, Clone)]
pub(super) struct PendingSplit {
    pub(super) source: u32,
    pub(super) turns: u8,
    pub(super) first: crate::engine::NormalizedCrop,
    pub(super) second: crate::engine::NormalizedCrop,
}

pub(super) struct PendingJob {
    pub(super) request: u64,
    pub(super) doc: u64,
    pub(super) kind: JobKind,
    pub(super) path: PathBuf,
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
    Crop,
    Delete,
    Annotate,
    Search,
    Pin,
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
pub enum FindMessage {
    Open,
    Input(String),
    Submit,
    Step(i8),
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The engine has events waiting.
    Engine,
    OpenHostedWindow(PathBuf),
    /// Move this tab into a new window once that window is ready.
    /// `at` is the release point in this window. When another open window
    /// already covers that screen position, the tab moves there instead.
    DetachTab {
        tab: TabId,
        at: Option<Point>,
    },
    /// A last-tab drag may only merge into another existing window.
    DropSingleTab {
        tab: TabId,
        to: Option<window::Id>,
    },
    /// Move this tab into a window that is already open.
    MoveTab {
        tab: TabId,
        to: window::Id,
    },
    CloseHostedWindow,
    PageDragCommit {
        source: u32,
        slot: u32,
        clone: bool,
        zone: crate::ui::file_drop::Zone,
        pages: Vec<u32>,
    },
    WindowInput {
        source: window::Id,
        message: Box<Message>,
    },
    /// Another launch asked this window to focus an already-open document.
    ExternalActivate(crate::instance::ActivationCommand),
    /// Another process left an open-tab request or a merge-close signal.
    ExternalInbox,
    /// Native macOS application menu bar action.
    MenuCommand(macos_menu::MenuCommand),
    /// Native macOS trackpad gesture (pinch-to-zoom, two-finger smart zoom).
    TrackpadGesture(super::native_window::TrackpadGesture),
    Viewer(Interaction),
    Annotation(AnnotationMessage),

    Sidebar(crate::ui::sidebar::Message),
    Organizer(crate::ui::organizer::Message),
    Dialog(crate::ui::dialog::Message),
    Crop(crate::ui::crop::Message),
    Tabs(crate::ui::tabs::Message),
    /// Pointer position over the tab strip, or `None` once it leaves that strip.
    TabPointer(Option<Point>),
    Find(FindMessage),
    /// Only top toolbar clicks participate in Alt-click preference capture.
    ToolbarClick(ToolbarControl),
    ToolbarSliderReleased(ToolbarControl),
    SetView(ViewMode),
    SetReadingLayout(bool),
    ToggleImmersive,
    PresentationMouseMoved,
    DragWindow,
    WindowSize(Size),
    WindowAction(WindowAction),
    WindowMaximized {
        revision: u64,
        maximized: bool,
        minimized: bool,
    },
    OpenDialog,
    /// Reopen the documents that were still open when the app last quit.
    ReopenLastSession,
    Open(Option<PathBuf>),
    ToggleSidebar,
    /// Page jump kept for tests. The outline sends [`OpenOutline`] instead.
    #[cfg_attr(not(test), allow(dead_code))]
    GoTo(u32),
    NavigateBack,
    NavigateForward,
    PageInput(String),
    PageSubmit,
    ZoomTo(f32),
    /// Multiply the current zoom by this factor. One wheel notch uses the same
    /// factor as scrolling over the page.
    ZoomBy(f32),
    ZoomStep(i8),
    ZoomReset,
    Fit(Fit),
    Undo,
    Redo,
    Rotate(i8),
    InsertBlankPage,
    DeletePages,
    Extract,
    ExtractTo {
        tab: Option<TabId>,
        doc: u64,
        serial: u64,
        path: Option<PathBuf>,
        pages: Vec<u32>,
    },
    Save,
    SaveAs,
    CloseDocument,
    SaveTo {
        tab: Option<TabId>,
        doc: u64,
        serial: u64,
        path: Option<PathBuf>,
    },
    Compact,
    ToggleMore,
    SetRecentMenu(bool),
    OpenRecent(PathBuf),
    /// Drop one path from the recent-file list.
    RemoveRecent(PathBuf),
    /// Pin or unpin a welcome-page document. Pinned documents stay at the front.
    ToggleRecentPin(PathBuf),
    /// The pointer entered or left a welcome-page recent card.
    RecentCardHover {
        path: PathBuf,
        hovered: bool,
    },
    /// Step the welcome-page tip. Negative is the previous tip.
    WelcomeTip(i8),
    ClearRecentFiles,
    Export,
    Print,
    CancelPrint,
    PrintOwner {
        tab: Option<TabId>,
        owner: isize,
        doc: u64,
        serial: u64,
    },
    PrintTarget {
        tab: Option<TabId>,
        doc: u64,
        serial: u64,
        target: Once<Result<Option<print::Target>, String>>,
    },
    SetTheme(ThemeMode),
    SystemThemeChanged(iced::theme::Mode),
    SetLanguage(Language),
    ShowSettings,
    ShowAbout,
    ShowChangelog,
    ShowHiddenOptions,
    SetChromeStyle(theme::ChromeStyle),
    SetFontRendering(FontRendering),
    SetWheelBehavior(WheelBehavior),
    SetSinglePageWheel(WheelBehavior),
    SetLeftButton(LeftButtonHabit),
    SetAccentStyle(AccentStyle),
    ToggleVrrCompat,
    ToggleHighZoom,
    ToggleScrollInertia,
    TogglePageNightMode,
    TogglePortableMode,
    ToggleRemember,
    ToggleOpenInTabs,
    WindowFocus(bool),
    OpenExternal(PathBuf),
    ClearReading,
    OpenProject(bool),
    CheckUpdates,
    DefaultPdf,
    DefaultPdfResult(Result<(), String>),
    Escape,
    Key(keyboard::Event),
    /// Ctrl/Cmd+C or V already captured by a text field, usually the page box.
    /// Find and annotation text editing keep those chords for themselves.
    CapturedKey(keyboard::Event),
    FileDropped(PathBuf),
    FileHovered(PathBuf),
    FileHoverLeft,
    ExternalPoll,
    ExternalPosition(Option<Point>),
    ResolveFileDrop(Option<Point>),
    #[cfg(test)]
    DropAt {
        paths: Vec<PathBuf>,
        point: Option<Point>,
    },
    ScaleFactor(f32),
    ToolbarHover {
        control: ToolbarControl,
        hovered: bool,
    },
    Tick(Instant),
    Animate(Instant),
    CompactCache(Instant),
    CachePacked(Box<crate::ui::viewer::PackedImages>),
    /// A frame of the scroll test.
    Frame(Instant),
    DismissToast,
    CopyDocumentPath,
    MergeAllWindows,
    Screenshot(Once<window::Screenshot>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastAction {
    pub label: String,
    pub message: Message,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub tone: Tone,
    /// `None` while the work it reports on is still running.
    pub expires: Option<Instant>,
    pub progress: Option<f32>,
    pub action: Option<ToastAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditKind {
    Rotate,
    Delete,
}

pub(crate) struct PageEditAnimation {
    pub source: u32,
    pub old_rotation: u8,
    pub old_crop: crate::engine::NormalizedCrop,
    pub old_page_points: Size,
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
    pub(super) reader_rects: Vec<Rectangle>,
    pub(super) old_page_count: u32,
    pub(super) progress: Tween,
    /// When `Some(radians)`, displays an interactive live rotation preview (e.g. macOS
    /// two-finger trackpad twist) instead of advancing `progress`.
    live_angle: Option<f32>,
    /// Starting angle in radians for `EditKind::Rotate` so releasing a live trackpad
    /// rotation seamlessly continues to the snapped 90° target (or snaps back to 0°).
    start_angle: f32,
}

impl EditAnimation {
    pub(super) fn new(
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
            live_angle: None,
            start_angle: 0.0,
        }
    }

    pub(super) fn live_rotate(
        pages: Vec<PageEditAnimation>,
        old_page_count: u32,
        sidebar_offset: f32,
        sidebar_tops: Vec<f32>,
        reader_rects: Vec<Rectangle>,
    ) -> Self {
        Self {
            kind: EditKind::Rotate,
            pages,
            sidebar_offset,
            sidebar_tops,
            reader_rects,
            old_page_count,
            progress: Tween::new(0.0),
            live_angle: Some(0.0),
            start_angle: 0.0,
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live_angle.is_some()
    }

    pub(crate) fn live_angle(&self) -> Option<f32> {
        self.live_angle
    }

    pub(super) fn set_live_angle(&mut self, radians: f32) {
        self.live_angle = Some(radians);
    }

    pub(super) fn set_start_angle(&mut self, radians: f32) {
        self.start_angle = radians;
    }

    /// Transitions a live rotation preview into a smooth snap-back animation to 0°.
    pub(super) fn snap_back_from_live(&mut self) {
        let Some(angle) = self.live_angle.take() else {
            return;
        };
        self.start_angle = angle;
        for page in &mut self.pages {
            page.turns = 0;
        }
        self.progress = Tween::new(0.0);
        self.progress.start(1.0, crate::motion::duration::STANDARD);
    }

    pub(super) fn restart(&mut self) {
        let duration = match self.kind {
            EditKind::Rotate => crate::motion::duration::EDIT_ROTATE,
            EditKind::Delete => crate::motion::duration::EDIT_DELETE,
        };
        self.progress.start(1.0, duration);
    }

    pub(super) fn advance(&mut self, now: Instant) {
        if self.live_angle.is_none() {
            self.progress.advance(now);
        }
    }

    pub(super) fn is_active(&self, now: Instant) -> bool {
        self.live_angle.is_none()
            && (self.progress.value < self.progress.to || self.progress.is_active(now))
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

    pub(super) fn transform_from(
        &self,
        page: &PageEditAnimation,
        old: Rectangle,
        target: Rectangle,
    ) -> EditTransform {
        let progress = self.progress.value;
        let center = Point::new(
            old.center_x() + (target.center_x() - old.center_x()) * progress,
            old.center_y() + (target.center_y() - old.center_y()) * progress,
        );

        let (angle, scale, opacity) = match self.kind {
            EditKind::Rotate => {
                if let Some(live) = self.live_angle {
                    return EditTransform {
                        center: Point::new(old.center_x(), old.center_y()),
                        angle: live,
                        scale: 1.0,
                        opacity: 1.0,
                    };
                }
                let target_angle = page.turns as f32 * std::f32::consts::FRAC_PI_2;
                let angle = self.start_angle + (target_angle - self.start_angle) * progress;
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

    /// Applies the same rigid motion the page bitmap uses, then runs `draw`
    /// in that picture's local coordinates (`old`).
    pub(crate) fn with_motion(
        &self,
        frame: &mut canvas::Frame,
        page: &PageEditAnimation,
        old: Rectangle,
        target: Rectangle,
        draw: impl FnOnce(&mut canvas::Frame, EditTransform),
    ) {
        let transform = self.transform_from(page, old, target);
        frame.with_save(|frame| {
            frame.translate(Vector::new(transform.center.x, transform.center.y));
            frame.rotate(iced::Radians(transform.angle));
            frame.scale(transform.scale);
            frame.translate(Vector::new(-old.center_x(), -old.center_y()));
            draw(frame, transform);
        });
    }

    pub(crate) fn draw_thumbnail(
        &self,
        frame: &mut canvas::Frame,
        page: &PageEditAnimation,
        old: Rectangle,
        target: Rectangle,
    ) {
        let Some(handle) = page.snapshot.thumbnail.clone() else {
            return;
        };
        self.with_motion(frame, page, old, target, |frame, transform| {
            frame.draw_image(
                old,
                iced_image::Image::new(handle).opacity(transform.opacity),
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
    pub(super) id: u64,
    pub searching: bool,
    /// The search stopped at the engine's limit: there are more matches.
    pub capped: bool,
}

impl Find {
    /// Identifies the find field for focus operations.
    pub const FIELD: &'static str = "find";
}

/// Window lifecycle, saved geometry, and native menu sync state.
pub(super) struct WindowRuntime {
    pub(super) id: window::Id,
    pub(super) process_entry: bool,
    pub(super) state_revision: u64,
    pub(super) saved: crate::preferences::WindowPreferences,
    pub(super) pending_initial_maximize_until: Option<Instant>,
    pub(super) prefs_save_at: Option<Instant>,
    pub(super) shown: bool,
    pub(super) focused: bool,
    pub(super) bring_to_front_on_ready: bool,
    pub(super) last_menu_state: Option<macos_menu::MenuState>,
}

/// In-flight detached print job state.
pub(super) struct PendingPrint {
    pub(super) request: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) last_progress_at: Instant,
    pub(super) slow_warned: bool,
}

/// Window-owned print, dialog, and leave-confirmation state.
#[derive(Default)]
pub(super) struct AsyncJobs {
    pub(super) pending_print: Option<PendingPrint>,
    pub(super) dialog_serial: u64,
    pub(super) estimate_revision: u64,
    pub(super) leave_action: Option<LeaveAction>,
    pub(super) leave_after_save: bool,
}

impl AsyncJobs {
    pub(super) fn next_dialog_serial(&mut self) -> u64 {
        self.dialog_serial += 1;
        self.dialog_serial
    }

    pub(super) fn next_estimate_revision(&mut self) -> u64 {
        self.estimate_revision += 1;
        self.estimate_revision
    }
}

/// Transient pointer, trackpad gesture, sidebar resize, and multi-file drop batch state.
#[derive(Default)]
pub(super) struct InteractionState {
    pub(super) annotation_consumed_press: bool,
    pub(super) annotation_space_held: bool,
    /// Space is held in the reader, so the left button pans. Text fields never
    /// set this: a focused input captures Space before the app sees the key.
    pub(super) reader_space_held: bool,
    pub(super) trackpad_rotate_accum: f32,
    pub(super) pending_rotate_start_angle: Option<f32>,
    pub(super) sidebar_resize_origin: Option<Option<f32>>,
    pub(super) dropped_paths: Vec<PathBuf>,
    pub(super) recent_drop_batch_at: Option<Instant>,
}

impl InteractionState {
    pub(super) fn reset_annotation_pointer(&mut self) {
        self.annotation_consumed_press = false;
        self.annotation_space_held = false;
        self.reader_space_held = false;
    }
}

/// Toolbar button hover highlight animation state.
pub(super) struct ToolbarHover {
    pub(super) control: Option<ToolbarControl>,
    pub(super) amount: Tween,
}

impl ToolbarHover {
    pub(super) fn new() -> Self {
        Self {
            control: None,
            amount: Tween::new(0.0),
        }
    }

    pub(super) fn clear(&mut self) {
        self.control = None;
        self.amount = Tween::new(0.0);
    }

    pub(super) fn amount_for(&self, control: ToolbarControl) -> f32 {
        if self.control == Some(control) {
            self.amount.value
        } else {
            0.0
        }
    }

    pub(super) fn is_active(&self, now: Instant) -> bool {
        self.amount.is_active(now)
    }

    pub(super) fn advance(&mut self, now: Instant) {
        self.amount.advance(now);
    }

    pub(super) fn set(&mut self, control: ToolbarControl, hovered: bool) {
        if hovered {
            if self.control != Some(control) {
                self.control = Some(control);
                self.amount = Tween::new(0.0);
            }
            self.amount
                .retarget(1.0, crate::motion::duration::TOOLBAR_HOVER);
        } else if self.control == Some(control) {
            self.amount
                .retarget(0.0, crate::motion::duration::TOOLBAR_HOVER);
        }
    }
}
