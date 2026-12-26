//! UI-agnostic multi-tab document session state.
//!
//! Each open document tab owns a self-contained [`TabSession`] (including its
//! own [`Engine`] worker sharing the process-wide PDFium singleton, [`Viewer`]
//! tile/thumbnail caches & scroll position, page [`EditHistory`],
//! [`AnnotationState`], undo/redo timelines, and find state).
//!
//! Loaded sessions stay in the registry; selecting a tab changes the active
//! session ID.
//! Any platform UI (macOS top capsule bar, or any future Windows bar / vertical
//! list / dropdown) consumes only `App::tab_entries()` and dispatches
//! [`crate::ui::tabs::Message`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use iced::futures::channel::mpsc as futures_mpsc;
use iced::{Point, Task};

use crate::annotation::AnnotationState;
use crate::engine::{self, Engine};
use crate::motion::{self, Tween};
use crate::preferences::{FontRendering, WheelBehavior};
use crate::ui::order::{EditHistory, PageOrder};
use crate::ui::viewer::Viewer;
use crate::ui::{self, organizer, sidebar, theme};

use super::{
    App, Find, LeaveAction, Message, Opening, PendingEdit, PendingJob, Tone, UndoEntry, ViewMode,
    file_drop, navigation,
};

/// Runtime identity of a tab, independent of its position or document path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(u64);

impl TabId {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut id = NEXT.load(Ordering::Relaxed);
        loop {
            let next = id.checked_add(1).expect("tab IDs exhausted");
            match NEXT.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(id),
                Err(current) => id = current,
            }
        }
    }
}

/// Pointer travel in logical pixels before a tab press becomes a drag gesture.
pub(super) const TAB_DRAG_START_THRESHOLD: f32 = 6.0;
/// Number of most recently used dormant tabs whose decoded page tiles stay warm
/// for instant zero-re-render switching; older dormant tabs release their
/// decoded tile buffers to keep multi-tab memory bounded.
const HOT_DORMANT_TABS: usize = 2;

/// Distance outside the tab bar (in logical pixels) that triggers tear-off preview.
pub(super) const TAB_DETACH_DISTANCE: f32 = 32.0;

/// Hysteresis distance (in logical pixels) inside which a torn-off tab snaps back.
pub(super) const TAB_REATTACH_DISTANCE: f32 = 22.0;

/// Active pointer drag gesture on a tab in the tab bar.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TabDrag {
    pub id: TabId,
    pub start: Option<iced::Point>,
    pub current: Option<iced::Point>,
    /// Pointer offset from the dragged tab's left edge (in logical pixels) so
    /// the tab tracks the cursor smoothly during in-bar reordering.
    pub grab_offset_x: Option<f32>,
    pub moved: bool,
    pub detached: bool,
    /// The last tab can merge into a sibling, but cannot tear off into a new window.
    pub merge_only: bool,
    /// Another window in this process that the pointer is over.
    pub over: Option<iced::window::Id>,
    /// Bidirectional morph progress (`0.0` = tab capsule, `1.0` = mini app window).
    pub detach_morph: Tween,
}

/// Complete self-contained state of a single document tab (active or dormant).
pub(crate) struct TabSession {
    // --- crate 内 UI / annotation 需读取的字段 ---
    pub viewer: Viewer,
    pub view_mode: ViewMode,
    pub order: PageOrder,
    pub edits: EditHistory,
    pub viewer_order: PageOrder,
    pub organizer: organizer::State,
    pub annotation: AnnotationState,
    pub(crate) bookmarks: super::bookmarks::BookmarkSession,
    pub crop: Option<ui::crop::CropSession>,
    pub page_input: String,
    pub find: Find,
    pub opening: Option<Opening>,

    // --- 仅限 src/app/ 内部使用的协调字段（编译器禁止 UI 越界访问）---
    pub(super) pending_edit: Option<PendingEdit>,
    /// In-flight clipboard copy of this session's pages. The result is stored
    /// process-wide so another tab can paste it without this tab staying selected.
    pub(super) page_copy: Option<(u64, bool)>,
    /// Ctrl+V arrived before the copy finished. Paste once the bytes land.
    pub(super) page_paste_waiting: bool,
    pub(super) pending_job: Option<PendingJob>,
    pub(super) engine: Engine,
    pub(super) events: mpsc::Receiver<engine::Event>,
    pub(super) pending: Arc<AtomicBool>,
    pub(super) active_flag: Arc<AtomicBool>,
    /// Increments when this session starts loading or replacing a document.
    pub(super) load_generation: u64,
    /// Clone of the worker event sender, used to route queued results after a move.
    #[allow(dead_code)]
    pub(super) event_sink: mpsc::Sender<engine::Event>,
    pub(super) navigation: navigation::History,
    pub(super) sidebar_tab: sidebar::Tab,
    pub(super) undo_timeline: Vec<UndoEntry>,
    pub(super) redo_timeline: Vec<UndoEntry>,
    pub(super) last_wanted: Option<(u64, engine::Wanted)>,
    pub(super) reader_sidebar_open: bool,
    pub(super) reading_suppressed: bool,
}

/// All loaded sessions, including the active one, stay in this registry.
pub(crate) struct TabSessions {
    loaded: std::collections::HashMap<TabId, TabSession>,
    current: Option<TabId>,
    welcome: Option<TabSession>,
}

impl TabSessions {
    pub(super) fn new(welcome: TabSession) -> Self {
        Self {
            loaded: Default::default(),
            current: None,
            welcome: Some(welcome),
        }
    }

    pub(super) fn get(&self, id: TabId) -> Option<&TabSession> {
        self.loaded.get(&id)
    }

    pub(super) fn viewer_mut(&mut self, id: TabId) -> Option<&mut Viewer> {
        self.loaded.get_mut(&id).map(|session| &mut session.viewer)
    }

    pub(super) fn set_reader_options(&mut self, high_zoom: bool, inertia: bool) {
        for session in self.loaded.values_mut().chain(self.welcome.iter_mut()) {
            session.viewer.set_high_zoom(high_zoom);
            session.viewer.set_scroll_inertia(inertia);
            if !inertia {
                session.organizer.clamp(session.viewer.page_count());
            }
        }
    }

    pub(super) fn set_font_rendering(&mut self, rendering: FontRendering) {
        for session in self.loaded.values_mut().chain(self.welcome.iter_mut()) {
            session.set_font_rendering(rendering);
        }
    }

    pub(super) fn set_page_night_mode(&mut self, enabled: bool) {
        for session in self.loaded.values_mut().chain(self.welcome.iter_mut()) {
            session.set_page_night_mode(enabled);
        }
    }

    fn bind_welcome(&mut self, id: TabId) {
        if self.current.is_none() {
            let session = self.welcome.take().expect("welcome session");
            self.loaded.insert(id, session);
            self.current = Some(id);
        }
    }

    /// When the last document closes, retain its cleared view and worker for
    /// the welcome screen, with no associated live tab identity.
    pub(super) fn return_to_welcome(&mut self) {
        if let Some(id) = self.current.take() {
            self.welcome = self.loaded.remove(&id);
        }
        self.loaded.clear();
        self.active_flag.store(true, Ordering::Release);
    }
}

impl std::ops::Deref for TabSessions {
    type Target = TabSession;

    fn deref(&self) -> &TabSession {
        match self.current {
            Some(id) => self.loaded.get(&id).expect("selected tab session"),
            None => self.welcome.as_ref().expect("welcome session"),
        }
    }
}

impl std::ops::DerefMut for TabSessions {
    fn deref_mut(&mut self) -> &mut TabSession {
        match self.current {
            Some(id) => self.loaded.get_mut(&id).expect("selected tab session"),
            None => self.welcome.as_mut().expect("welcome session"),
        }
    }
}

pub(super) struct TabRuntime {
    pub(super) engine: Engine,
    pub(super) events: mpsc::Receiver<engine::Event>,
    pub(super) pending: Arc<AtomicBool>,
    pub(super) active_flag: Arc<AtomicBool>,
    pub(super) event_sink: mpsc::Sender<engine::Event>,
}

pub(super) fn spawn_engine_for_tab(
    waker: &futures_mpsc::UnboundedSender<()>,
    sharp_lcd: bool,
) -> TabRuntime {
    let (sender, events) = mpsc::channel();
    let active_flag = Arc::new(AtomicBool::new(true));
    let pending = Arc::new(AtomicBool::new(false));
    let sink = sender.clone();
    let engine = Engine::spawn({
        let active_flag = active_flag.clone();
        let pending = pending.clone();
        let waker = waker.clone();
        #[cfg(test)]
        let bind_clipboard = super::page_clipboard::bind_worker();
        move |event| {
            #[cfg(test)]
            bind_clipboard();
            let page_copied = matches!(event, engine::Event::PagesCopied { .. });
            super::page_clipboard::publish_event(&event);
            let _ = sender.send(event);
            // A finished page copy has to wake the window even after the user
            // has already switched to the tab they want to paste into.
            if page_copied {
                let _ = waker.unbounded_send(());
            }
            if active_flag.load(Ordering::Acquire) && !pending.swap(true, Ordering::SeqCst) {
                let _ = waker.unbounded_send(());
            }
        }
    });
    engine.set_lcd_text(sharp_lcd);
    TabRuntime {
        engine,
        events,
        pending,
        active_flag,
        event_sink: sink,
    }
}

impl TabSession {
    fn set_font_rendering(&mut self, rendering: FontRendering) {
        if self.engine.set_lcd_text(rendering == FontRendering::Sharp) {
            self.viewer.invalidate_tiles();
            self.last_wanted = None;
        }
    }

    fn set_page_night_mode(&mut self, enabled: bool) {
        if self.viewer.page_night_mode() != enabled {
            self.viewer.set_page_night_mode(enabled);
            self.last_wanted = None;
        }
    }

    pub(super) fn fresh(
        runtime: TabRuntime,
        viewer: Viewer,
        sidebar_tab: sidebar::Tab,
        reader_sidebar_open: bool,
    ) -> Self {
        Self {
            viewer,
            view_mode: ViewMode::Reader,
            order: PageOrder::default(),
            edits: EditHistory::default(),
            viewer_order: PageOrder::default(),
            organizer: organizer::State::default(),
            annotation: AnnotationState::default(),
            bookmarks: super::bookmarks::BookmarkSession::default(),
            crop: None,
            page_input: String::new(),
            find: Find::default(),
            opening: None,
            pending_edit: None,
            page_copy: None,
            page_paste_waiting: false,
            pending_job: None,
            engine: runtime.engine,
            events: runtime.events,
            pending: runtime.pending,
            active_flag: runtime.active_flag,
            load_generation: 0,
            event_sink: runtime.event_sink,
            navigation: navigation::History::default(),
            sidebar_tab,
            undo_timeline: Vec::new(),
            redo_timeline: Vec::new(),
            last_wanted: None,
            reader_sidebar_open,
            reading_suppressed: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.viewer.document().is_some()
            && (self.edits.dirty() || self.annotation.is_dirty() || self.bookmarks.dirty())
    }

    pub(crate) fn outline(&self) -> &[engine::OutlineItem] {
        let original = self
            .viewer
            .document()
            .map_or(&[][..], |doc| doc.outline.as_slice());
        self.bookmarks.items(original)
    }

    pub(super) fn annotation_snapshot(
        &self,
    ) -> crate::annotation::rasterize::AnnotationExportSnapshot {
        self.annotation.export_snapshot(
            self.viewer_order.as_sources(),
            |source| self.edits.current().rotation_of(source),
            |source| {
                self.edits
                    .current()
                    .crop_of(source)
                    .unwrap_or(engine::NormalizedCrop::FULL)
            },
            |slot| {
                let sz = self.viewer.size(slot);
                iced::Size::new(sz.width, sz.height)
            },
        )
    }

    pub fn document_path(&self) -> Option<&Path> {
        self.viewer
            .document()
            .map(|doc| doc.path.as_path())
            .or_else(|| self.opening.as_ref().map(|o| o.path.as_path()))
    }
}

/// One entry in `App`'s ordered tab strip.
///
/// Label and animation state for a tab in the window display order.
pub(crate) struct TabSlot {
    pub id: TabId,
    pub title: String,
    pub path: Option<PathBuf>,
    pub demo_dirty: bool,
    /// Animated relative width weight in `[0.0, 1.0]` used to smoothly expand
    /// or collapse tabs on open, close, and tear-off drag.
    pub width: Tween,
    /// Temporary horizontal translation offset in logical pixels (FLIP slide
    /// animation during in-bar tab reordering, tweening smoothly back to `0.0`).
    pub slide_x: Tween,
    /// Marks a slot that is animating closed before final removal.
    pub closing: bool,
    /// Monotonic activation sequence used for LRU dormant tile cache trimming.
    pub(super) last_active_seq: u64,
}

impl TabSlot {
    pub fn active(title: impl Into<String>, path: Option<PathBuf>) -> Self {
        Self {
            id: TabId::new(),
            title: title.into(),
            path,
            demo_dirty: false,
            width: Tween::new(1.0),
            slide_x: Tween::new(0.0),
            closing: false,
            last_active_seq: 0,
        }
    }

    pub(crate) fn demo(title: impl Into<String>, dirty: bool) -> Self {
        Self {
            id: TabId::new(),
            title: title.into(),
            path: None,
            demo_dirty: dirty,
            width: Tween::new(1.0),
            slide_x: Tween::new(0.0),
            closing: false,
            last_active_seq: 0,
        }
    }

    fn is_dormant_dirty(&self, sessions: &TabSessions) -> bool {
        sessions
            .get(self.id)
            .map_or(self.demo_dirty, TabSession::is_dirty)
    }

    pub(super) fn effective_path<'a>(&'a self, sessions: &'a TabSessions) -> Option<&'a Path> {
        sessions
            .get(self.id)
            .and_then(TabSession::document_path)
            .or(self.path.as_deref())
    }
}

/// Derives the concise display name shown in the tab bar for `path`.
pub(super) fn title_for_path(path: &Path, fallback: Option<&str>) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| fallback.filter(|t| !t.is_empty()).map(str::to_owned))
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Compares two document paths for tab deduplication, canonicalizing when both
/// exist on disk and falling back to normalized path equality otherwise.
pub(super) fn same_document_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => {
            crate::instance::normalize_document_key(a) == crate::instance::normalize_document_key(b)
        }
    }
}

impl App {
    pub(super) fn active_live_tab(&self) -> Option<usize> {
        self.active_tab_id.and_then(|id| self.live_tab_index(id))
    }

    pub(crate) fn active_tab_index(&self) -> usize {
        self.active_live_tab().unwrap_or_default()
    }

    pub(crate) fn live_tab_index(&self, id: TabId) -> Option<usize> {
        self.tab_slots
            .iter()
            .position(|slot| slot.id == id && !slot.closing)
    }

    /// UI-agnostic view model for all open document tabs, consumed by macOS's
    /// floating tab bar and any future Windows tab UI layout.
    pub(crate) fn tab_entries(&self) -> Vec<ui::tabs::TabEntry> {
        let active = self.active_tab_index();
        self.tab_slots
            .iter()
            .enumerate()
            .map(|(idx, slot)| {
                let dirty = if idx == active {
                    self.is_dirty() || slot.demo_dirty
                } else {
                    slot.is_dormant_dirty(&self.tab)
                };
                ui::tabs::TabEntry::new(slot.title.clone(), dirty).with_motion(
                    slot.width.value,
                    slot.closing,
                    slot.slide_x.value,
                )
            })
            .collect()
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

    pub(super) fn sync_active_tab_slot(&mut self) {
        let active = self.active_tab_index();
        let active_info = self
            .document()
            .map(|doc| {
                (
                    title_for_path(&doc.path, Some(&doc.title)),
                    Some(doc.path.clone()),
                )
            })
            .or_else(|| {
                self.tab
                    .opening
                    .as_ref()
                    .map(|o| (title_for_path(&o.path, None), Some(o.path.clone())))
            });
        let Some((title, path)) = active_info else {
            return;
        };
        if self.tab_slots.is_empty() {
            let slot = TabSlot::active(title, path);
            self.tab.bind_welcome(slot.id);
            self.active_tab_id = Some(slot.id);
            self.tab_slots.push(slot);
        } else if let Some(slot) = self.tab_slots.get_mut(active)
            && (!self.options.demo_tabs || slot.path.is_some())
        {
            slot.title = title;
            slot.path = path;
        }
    }

    pub(super) fn find_tab_by_path(&self, target: &Path) -> Option<usize> {
        let active = self.active_tab_index();
        for (idx, slot) in self.tab_slots.iter().enumerate() {
            if slot.closing {
                continue;
            }
            let path = if idx == active {
                self.document()
                    .map(|doc| doc.path.as_path())
                    .or_else(|| self.opening_path().map(PathBuf::as_path))
                    .or(slot.path.as_deref())
            } else {
                slot.effective_path(&self.tab)
            };
            if let Some(p) = path
                && same_document_path(p, target)
            {
                return Some(idx);
            }
        }
        None
    }

    pub(super) fn first_dirty_dormant_tab(&self) -> Option<usize> {
        let active = self.active_tab_index();
        self.tab_slots
            .iter()
            .enumerate()
            .find(|(idx, slot)| *idx != active && !slot.closing && slot.is_dormant_dirty(&self.tab))
            .map(|(idx, _)| idx)
    }

    pub(super) fn live_tab_count(&self) -> usize {
        self.tab_slots.iter().filter(|slot| !slot.closing).count()
    }

    pub(super) fn advance_tab_animations(&mut self, now: Instant) {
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
                removed_any = true;
            } else {
                idx += 1;
            }
        }
        if removed_any {
            if self.tab_pointer.is_none() {
                self.hovered_tab = None;
            }
            self.sync_instance_documents();
        }
        // The strip moved under a cursor that never left. Re-arm the close button
        // on whichever live tab now covers that point.
        self.retarget_tab_hover();
    }

    pub(super) fn note_tab_pointer(&mut self, point: Option<Point>) {
        self.tab_pointer = point;
        if point.is_none() {
            self.hovered_tab = None;
            return;
        }
        self.retarget_tab_hover();
    }

    /// Points the close button at the live tab under [`Self::tab_pointer`].
    pub(super) fn retarget_tab_hover(&mut self) {
        if self.tab_drag.is_some() {
            return;
        }
        let Some(point) = self.tab_pointer else {
            return;
        };
        let strip = ui::tabs::bar_rect(self, self.window_size.width);
        if !strip.contains(point) {
            self.tab_pointer = None;
            self.hovered_tab = None;
            return;
        }
        self.hovered_tab = ui::tabs::drag_slots(self)
            .into_iter()
            .find_map(|(index, x, width)| {
                (point.x >= x && point.x < x + width)
                    .then(|| {
                        self.tab_slots
                            .get(index)
                            .filter(|slot| !slot.closing)
                            .map(|slot| slot.id)
                    })
                    .flatten()
            });
    }

    fn touch_active_tab_seq(&mut self) {
        let active = self.active_tab_index();
        self.tab_activation_seq = self.tab_activation_seq.saturating_add(1);
        if let Some(slot) = self.tab_slots.get_mut(active) {
            slot.last_active_seq = self.tab_activation_seq;
        }
    }

    /// Keeps the `HOT_DORMANT_TABS` most recently visited dormant tabs warm and
    /// releases decoded page tile buffers on older dormant tabs so multi-tab
    /// memory stays bounded.
    fn trim_dormant_tab_caches(&mut self) {
        let active = self.active_tab_index();
        let mut dormant: Vec<(usize, u64)> = self
            .tab_slots
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                (idx != active && !slot.closing && self.tab.loaded.contains_key(&slot.id))
                    .then_some((idx, slot.last_active_seq))
            })
            .collect();
        if dormant.len() <= HOT_DORMANT_TABS {
            return;
        }
        dormant.sort_by_key(|b| std::cmp::Reverse(b.1));
        for &(idx, _) in &dormant[HOT_DORMANT_TABS..] {
            if let Some(session) = self.tab.loaded.get_mut(&self.tab_slots[idx].id) {
                session.viewer.invalidate_tiles();
                session.last_wanted = None;
            }
        }
    }

    fn deactivate_tab(&mut self) {
        self.commit_bookmark_rename();
        if self.tab.annotation.commit_text_edit() {
            self.record_annotation_undo();
        }
        self.tab.annotation.cancel_drag();
        self.save_reading();
        self.tab.sidebar_tab = self.sidebar.tab;
        self.tab.active_flag.store(false, Ordering::Release);
    }

    fn new_tab_session(&self) -> TabSession {
        let runtime = spawn_engine_for_tab(
            &self.waker,
            self.hidden.font_rendering == FontRendering::Sharp,
        );
        let mut fresh_viewer = Viewer::default();
        fresh_viewer.set_wheel_zoom_default(self.hidden.wheel_behavior == WheelBehavior::Zoom);
        fresh_viewer.set_high_zoom(self.hidden.high_zoom);
        fresh_viewer.set_scroll_inertia(self.hidden.scroll_inertia);
        fresh_viewer.set_page_night_mode(self.hidden.page_night_mode && self.palette.is_dark);
        if let Some(scale) = self.options.scale_factor {
            fresh_viewer.set_scale_factor(scale);
        }
        TabSession::fresh(runtime, fresh_viewer, sidebar::Tab::Pages, true)
    }

    fn activate_loaded_tab(&mut self, id: TabId) -> Task<Message> {
        self.active_tab_id = Some(id);
        self.tab.current = Some(id);
        self.tab.active_flag.store(true, Ordering::Release);
        self.sidebar.tab = self.tab.sidebar_tab;
        self.hovered_tab = None;
        self.finish_tab_activation()
    }

    fn open_unloaded_tab(&mut self, id: TabId, path: PathBuf) -> Task<Message> {
        let session = self.new_tab_session();
        self.tab.loaded.insert(id, session);
        self.tab.current = Some(id);
        self.active_tab_id = Some(id);
        self.sidebar.tab = self.tab.sidebar_tab;
        self.jobs.next_dialog_serial();
        self.hovered_tab = None;
        self.tab_drag = None;
        self.gesture.reset_annotation_pointer();
        self.motion.set_annotation(false);
        self.motion.set_find(false);
        self.sidebar.clear_document();
        self.tab.organizer.set_document(0);
        self.sync_reader_viewport();
        self.touch_active_tab_seq();
        self.trim_dormant_tab_caches();
        self.open(path);
        sidebar::reset_scroll()
    }

    fn finish_tab_activation(&mut self) -> Task<Message> {
        self.jobs.next_dialog_serial();
        self.gesture.reset_annotation_pointer();
        self.view_transition = None;
        self.edit_animation = None;
        self.external_drop = file_drop::State::default();
        self.clone_drag_slot = None;
        self.close_more_menu();

        if let Some(doc) = self.document().cloned() {
            self.sidebar.update_document(&doc);
            self.refresh_bookmarks();
            self.sidebar
                .clamp_pages(&self.tab.order, &self.tab.viewer_order);
        } else {
            self.sidebar.clear_document();
        }
        if self.document().is_none() && self.tab.opening.is_none() {
            // The welcome page has no sidebar to animate. Keep the reader preference.
            self.sidebar.open = false;
            self.motion.sidebar = crate::motion::Spring::new(0.0);
        } else {
            self.sidebar.open =
                self.tab.view_mode == ViewMode::Reader && self.tab.reader_sidebar_open;
            self.motion.set_sidebar(self.sidebar.open);
        }
        self.motion.set_annotation(self.tab.annotation.mode_open);
        self.motion
            .set_annotation_popover(self.tab.annotation.should_show_properties());
        self.motion.set_find(self.tab.find.open);
        self.sync_reader_viewport();
        self.refresh_page_input();
        self.tab.viewer.set_high_zoom(self.hidden.high_zoom);
        self.tab
            .viewer
            .set_scroll_inertia(self.hidden.scroll_inertia);
        self.sync_wheel_zoom();
        self.touch_active_tab_seq();
        self.sync_active_tab_slot();
        self.trim_dormant_tab_caches();
        self.sync_instance_documents();
        let drain_task = self.drain();
        self.sync();
        Task::batch([drain_task, sidebar::reset_scroll()])
    }

    #[cfg(test)]
    pub(crate) fn bind_welcome_tab_for_test(&mut self, title: &str) -> TabId {
        let slot = TabSlot::active(title, Some(PathBuf::from(title)));
        let id = slot.id;
        self.tab.bind_welcome(id);
        self.active_tab_id = Some(id);
        self.tab_slots.push(slot);
        id
    }

    /// Removes a loaded tab from this window without dropping its session.
    ///
    /// The caller becomes the owner of the returned session and must place it
    /// on another window or put it back. A replacement welcome worker is
    /// created only when this was the window's last tab.
    pub(crate) fn export_loaded_tab(
        &mut self,
        id: TabId,
    ) -> Option<(TabSlot, TabSession, Task<Message>)> {
        let index = self.tab_slots.iter().position(|slot| slot.id == id)?;
        if !self.tab.loaded.contains_key(&id) {
            return None;
        }
        let was_current = self.tab.current == Some(id);
        if was_current {
            self.deactivate_tab();
        }
        let mut session = self.tab.loaded.remove(&id)?;
        if self.packing_tab == Some(id) {
            session.viewer.retry_compaction();
        }
        let slot = self.tab_slots.remove(index);
        let task = if was_current {
            if let Some(next) = self
                .tab_slots
                .iter()
                .find(|slot| !slot.closing)
                .map(|slot| slot.id)
            {
                if self.tab.loaded.contains_key(&next) {
                    self.activate_loaded_tab(next)
                } else if let Some(path) = self
                    .tab_slots
                    .iter()
                    .find(|slot| slot.id == next)
                    .and_then(|slot| slot.path.clone())
                {
                    self.open_unloaded_tab(next, path)
                } else {
                    self.active_tab_id = Some(next);
                    self.tab.current = None;
                    if self.tab.welcome.is_none() {
                        self.tab.welcome = Some(self.new_tab_session());
                    }
                    Task::none()
                }
            } else {
                self.active_tab_id = None;
                self.tab.current = None;
                if self.tab.welcome.is_none() {
                    self.tab.welcome = Some(self.new_tab_session());
                }
                self.sync_instance_documents();
                Task::none()
            }
        } else {
            Task::none()
        };
        Some((slot, session, task))
    }

    /// Selects `session` in this window. Queued engine events are drained as
    /// part of becoming the current tab.
    pub(crate) fn import_loaded_tab(
        &mut self,
        slot: TabSlot,
        mut session: TabSession,
        select: bool,
    ) -> Task<Message> {
        session.set_font_rendering(self.hidden.font_rendering);
        session.set_page_night_mode(self.hidden.page_night_mode && self.palette.is_dark);
        let mut slot = slot;
        // A tear-off collapses the source chip to width 0. The destination
        // must show that chip again; a zero weight is filtered out of the bar.
        slot.width = Tween::new(1.0);
        slot.slide_x = Tween::new(0.0);
        let id = slot.id;
        if self.tab_slots.iter().any(|existing| existing.id == id) {
            return Task::none();
        }
        self.tab_slots.push(slot);
        self.tab.loaded.insert(id, session);
        if !select && self.tab.current.is_some() {
            self.sync_instance_documents();
            return Task::none();
        }
        if self.tab.current.is_some() {
            self.deactivate_tab();
        }
        self.activate_loaded_tab(id)
    }

    /// Removes a tab whether or not its session has been loaded.
    pub(crate) fn export_tab(
        &mut self,
        id: TabId,
    ) -> Option<(TabSlot, Option<TabSession>, Task<Message>)> {
        if self.tab.loaded.contains_key(&id) {
            let (slot, session, task) = self.export_loaded_tab(id)?;
            return Some((slot, Some(session), task));
        }
        let index = self.tab_slots.iter().position(|slot| slot.id == id)?;
        let slot = self.tab_slots.remove(index);
        if self.active_tab_id == Some(id) {
            self.active_tab_id = self
                .tab_slots
                .iter()
                .find(|slot| !slot.closing)
                .map(|slot| slot.id);
        }
        Some((slot, None, Task::none()))
    }

    pub(crate) fn import_tab(
        &mut self,
        slot: TabSlot,
        session: Option<TabSession>,
        select: bool,
    ) -> Task<Message> {
        match session {
            Some(session) => self.import_loaded_tab(slot, session, select),
            None => {
                let mut slot = slot;
                slot.width = Tween::new(1.0);
                slot.slide_x = Tween::new(0.0);
                let id = slot.id;
                let path = slot.path.clone();
                if self.tab_slots.iter().any(|existing| existing.id == id) {
                    return Task::none();
                }
                self.tab_slots.push(slot);
                if select && self.tab.current.is_some() {
                    self.deactivate_tab();
                }
                if (select || self.tab.current.is_none())
                    && let Some(path) = path
                {
                    return self.open_unloaded_tab(id, path);
                }
                Task::none()
            }
        }
    }

    /// Choose a successor while the closing session still exists, then drop it.
    fn activate_slot_after_removal(&mut self, removed: TabId, next: usize) -> Task<Message> {
        self.tab.active_flag.store(false, Ordering::Release);
        let id = self.tab_slots[next].id;
        let task = if self.tab.loaded.contains_key(&id) {
            self.activate_loaded_tab(id)
        } else if let Some(path) = self.tab_slots[next].path.clone() {
            self.open_unloaded_tab(id, path)
        } else {
            // Preview-only tabs use the welcome screen for their content.
            self.tab.return_to_welcome();
            self.active_tab_id = Some(id);
            self.sync_instance_documents();
            Task::none()
        };
        self.tab.loaded.remove(&removed);
        task
    }

    pub(super) fn select_tab(&mut self, index: usize) -> Task<Message> {
        if index == self.active_tab_index() {
            self.reveal_active_tab();
            return Task::none();
        }
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        if self.tab_transition_blocked() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再切换标签页",
                    "Please wait for the current operation to finish before switching tabs",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        let id = self.tab_slots[index].id;
        if self.tab.loaded.contains_key(&id) {
            self.sync_active_tab_slot();
            self.touch_active_tab_seq();
            self.deactivate_tab();
            return self.activate_loaded_tab(id);
        }

        if let Some(path) = self.tab_slots[index].path.clone() {
            self.sync_active_tab_slot();
            self.touch_active_tab_seq();
            self.deactivate_tab();
            return self.open_unloaded_tab(id, path);
        }

        // Preview-only tab with no live document.
        self.active_tab_id = Some(id);
        Task::none()
    }

    pub(super) fn step_tab(&mut self, delta: i8) -> Task<Message> {
        let live: Vec<usize> = self
            .tab_slots
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| (!slot.closing).then_some(idx))
            .collect();
        if live.len() <= 1 {
            return Task::none();
        }
        let active = self.active_tab_index();
        let pos = live.iter().position(|&idx| idx == active).unwrap_or(0);
        let next_pos = if delta >= 0 {
            (pos + 1) % live.len()
        } else {
            (pos + live.len() - 1) % live.len()
        };
        self.select_tab(live[next_pos])
    }

    /// `1`–`8` select that tab in the visible order. `9` selects the last tab.
    pub(super) fn select_numbered_tab(&mut self, number: u8) -> Task<Message> {
        let mut live = self
            .tab_slots
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| (!slot.closing).then_some(idx));
        let slot = match number {
            1..=8 => live.nth(usize::from(number - 1)),
            9 => live.next_back(),
            _ => None,
        };
        slot.map_or_else(Task::none, |slot| self.select_tab(slot))
    }

    /// A live tab that is still the welcome page: no path and no document.
    fn existing_blank_tab(&self) -> Option<usize> {
        if self.options.demo_tabs {
            return None;
        }
        self.tab_slots.iter().position(|slot| {
            !slot.closing
                && slot.path.is_none()
                && self
                    .tab
                    .get(slot.id)
                    .is_none_or(|session| session.document_path().is_none())
        })
    }

    /// Ctrl/Cmd+T. The new tab is the welcome page, beside any documents
    /// already open. A second press returns to the welcome tab that is
    /// already there. The empty window is already that page.
    pub(super) fn open_new_tab(&mut self) -> Task<Message> {
        if self.tab_transition_blocked() {
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再打开标签页",
                    "Please wait for the current operation to finish before opening a tab",
                ),
                Tone::Info,
            );
            return Task::none();
        }
        if self.document().is_none() && self.tab.opening.is_none() && self.live_tab_count() == 0 {
            return Task::none();
        }
        self.immersive = false;
        if let Some(index) = self.existing_blank_tab() {
            let task = self.select_tab(index);
            self.reveal_active_tab();
            return task;
        }

        let sidebar_open = self.tab.reader_sidebar_open;
        self.sync_active_tab_slot();
        self.touch_active_tab_seq();
        if self.tab.current.is_some() {
            self.deactivate_tab();
        }
        let title = self.language.pick("新标签页", "New Tab").to_string();
        let mut slot = TabSlot::active(title, None);
        if !cfg!(test) && !self.tab_slots.is_empty() {
            slot.width.start(1.0, motion::duration::TAB_OPEN);
        }
        let id = slot.id;
        let mut session = self.new_tab_session();
        session.reader_sidebar_open = sidebar_open;
        self.tab.loaded.insert(id, session);
        self.tab_slots.push(slot);
        let task = self.activate_loaded_tab(id);
        self.reveal_active_tab();
        task
    }

    pub(super) fn open_in_tab(&mut self, path: PathBuf) -> Task<Message> {
        if self.tab_transition_blocked() {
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
        if self.document().is_none() && self.tab.opening.is_none() {
            self.open(path);
            return Task::none();
        }

        // Preserve the user's PDF sidebar/double-page layout preference if the
        // new tab is opening a static image.
        if crate::formats::is_image(&path) {
            let sidebar = if self.tab.view_mode == ViewMode::Organizer {
                self.tab.reader_sidebar_open
            } else {
                self.sidebar.open
            };
            self.pdf_layout_before_image
                .get_or_insert((sidebar, self.tab.viewer.is_double_page()));
        }

        self.sync_active_tab_slot();
        self.touch_active_tab_seq();
        self.deactivate_tab();
        let title = title_for_path(&path, None);
        let mut slot = TabSlot::active(title, Some(path.clone()));
        if !cfg!(test) && !self.tab_slots.is_empty() {
            slot.width.start(1.0, motion::duration::TAB_OPEN);
        }
        let id = slot.id;
        self.tab_slots.push(slot);
        self.open_unloaded_tab(id, path)
    }

    pub(super) fn request_close_tab(&mut self, index: usize) -> Task<Message> {
        self.commit_bookmark_rename();
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        if self.tab_transition_blocked() {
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

        let dirty = if index == self.active_tab_index() {
            self.is_dirty()
        } else {
            self.tab_slots[index].is_dormant_dirty(&self.tab)
        };
        if dirty {
            let switch_task = if index != self.active_tab_index() {
                self.select_tab(index)
            } else {
                Task::none()
            };
            let leave_task = self.request_leave(LeaveAction::CloseTab(
                self.tab_slots[self.active_tab_index()].id,
            ));
            return Task::batch([switch_task, leave_task]);
        }
        self.close_tab_now(index)
    }

    pub(super) fn close_tab_now(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        if self.live_tab_count() <= 1 {
            if self.options.demo_tabs && self.tab_slots[index].path.is_none() {
                self.tab_slots.clear();
                self.active_tab_id = None;
                self.hovered_tab = None;
                self.tab_drag = None;
                return Task::none();
            }
            return self.close_current_document();
        }

        self.hovered_tab = None;
        self.tab_drag = None;
        self.remember_closed_tab(self.closed_tab_path(index));

        let task = if cfg!(test) {
            if index != self.active_tab_index() {
                let slot = self.tab_slots.remove(index);
                self.tab.loaded.remove(&slot.id);
                self.sync_instance_documents();
                Task::none()
            } else {
                self.save_reading();
                let removed = self.tab_slots.remove(index).id;
                let next = index.min(self.tab_slots.len() - 1);
                self.activate_slot_after_removal(removed, next)
            }
        } else if index != self.active_tab_index() {
            self.tab.loaded.remove(&self.tab_slots[index].id);
            self.tab_slots[index].closing = true;
            self.tab_slots[index]
                .width
                .retarget(0.0, motion::duration::TAB_CLOSE);
            self.sync_instance_documents();
            Task::none()
        } else {
            self.save_reading();
            let next = self.nearest_live_tab(index);
            let removed = self.tab_slots[index].id;
            self.tab_slots[index].closing = true;
            self.tab_slots[index]
                .width
                .retarget(0.0, motion::duration::TAB_CLOSE);
            let Some(next) = next else {
                return self.close_current_document();
            };
            self.activate_slot_after_removal(removed, next)
        };
        // Tests remove the slot immediately. A running close keeps the old width
        // until the next frame, which leaves the pointer in the shrinking gap.
        self.retarget_tab_hover();
        task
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

    /// Live documents, in tab-strip order. Written when the last window quits.
    pub(super) fn quit_tab_paths(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for slot in self.tab_slots.iter().filter(|slot| !slot.closing) {
            let Some(path) = slot.effective_path(&self.tab) else {
                continue;
            };
            if path.as_os_str().is_empty()
                || out
                    .iter()
                    .any(|existing| same_document_path(existing, path))
            {
                continue;
            }
            out.push(path.to_path_buf());
        }
        if out.is_empty()
            && let Some(path) = self
                .document()
                .map(|doc| doc.path.clone())
                .or_else(|| self.opening_path().cloned())
                .filter(|path| !path.as_os_str().is_empty())
        {
            out.push(path);
        }
        out
    }

    /// Remembers the tabs still open when this process exits. An empty window
    /// leaves the previous quit list in place.
    pub(super) fn persist_quit_tabs(&self) {
        if cfg!(test)
            || self.options.demo_tabs
            || self.options.screenshot.is_some()
            || self.options.scroll_test.is_some()
        {
            return;
        }
        let paths = self.quit_tab_paths();
        if paths.is_empty() {
            return;
        }
        let _ = crate::preferences::save_quit_tabs(&paths);
    }

    /// Opens the documents that were still open when the app last quit.
    /// The first one loads now; the rest wait as background tabs.
    pub(super) fn reopen_last_session(&mut self) -> Task<Message> {
        if self.document().is_some() || self.tab.opening.is_some() {
            return Task::none();
        }
        let mut missing = 0usize;
        let available: Vec<PathBuf> = self
            .last_session_tabs
            .iter()
            .filter(|path| {
                if path.is_file() {
                    true
                } else {
                    missing += 1;
                    false
                }
            })
            .cloned()
            .collect();
        if available.is_empty() {
            self.notify(
                self.language.pick(
                    "找不到上次的标签页，无法重新打开。",
                    "Those documents are no longer there, so they cannot be reopened.",
                ),
                super::Tone::Error,
            );
            return Task::none();
        }
        if missing > 0 {
            self.notify(
                self.language.pick(
                    "有些标签页已经不在原路径，只重新打开了还在的文档。",
                    "Some of those documents are no longer there. The ones that remain were reopened.",
                ),
                super::Tone::Info,
            );
        }
        let mut paths = available.into_iter();
        let Some(first) = paths.next() else {
            return Task::none();
        };
        self.open(first);
        for path in paths {
            self.open_in_background_tab(path);
        }
        Task::none()
    }

    /// How many closed tabs Ctrl+Shift+T can bring back.
    const MAX_CLOSED_TABS: usize = 10;

    pub(super) fn remember_closed_tab(&mut self, path: Option<PathBuf>) {
        let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) else {
            return;
        };
        self.closed_tabs
            .retain(|existing| !same_document_path(existing, &path));
        self.closed_tabs.push(path);
        let extra = self.closed_tabs.len().saturating_sub(Self::MAX_CLOSED_TABS);
        if extra > 0 {
            self.closed_tabs.drain(0..extra);
        }
    }

    fn closed_tab_path(&self, index: usize) -> Option<PathBuf> {
        let slot = self.tab_slots.get(index)?;
        if index == self.active_tab_index() {
            self.document()
                .map(|doc| doc.path.clone())
                .or_else(|| self.opening_path().cloned())
                .or_else(|| slot.path.clone())
        } else {
            slot.effective_path(&self.tab).map(Path::to_path_buf)
        }
    }

    pub(super) fn reopen_closed_tab(&mut self) -> Task<Message> {
        let Some(path) = self.closed_tabs.pop() else {
            return Task::none();
        };
        if !path.is_file() {
            self.notify(
                self.language.pick(
                    "找不到刚关闭的文档，无法重新打开。",
                    "That closed document is no longer there, so it cannot be reopened.",
                ),
                super::Tone::Error,
            );
            return Task::none();
        }
        self.open_in_tab(path)
    }

    pub(super) fn reveal_active_tab(&mut self) {
        if self.chrome_style != theme::ChromeStyle::Windows || self.tab_slots.len() < 2 {
            self.tab_scroll_x = 0.0;
            return;
        }
        let track = ui::tabs::WindowsTabTrack::for_window(self);
        // Target the settled geometry so a newly opening tab stays in view
        // throughout its width animation. The viewport clamps every frame.
        let live_count = self.live_tab_count();
        if live_count < 2 || track.viewport >= live_count as f32 * ui::tabs::WIN_TAB_MIN_WIDTH {
            self.tab_scroll_x = 0.0;
            return;
        }
        let pos = self
            .tab_slots
            .iter()
            .take(self.active_tab_index())
            .filter(|slot| !slot.closing)
            .count();
        let start = pos as f32 * ui::tabs::WIN_TAB_MIN_WIDTH;
        let end = start + ui::tabs::WIN_TAB_MIN_WIDTH;
        self.tab_scroll_x = self
            .tab_scroll_x
            .clamp((end - track.viewport).clamp(0.0, start), start)
            .min((live_count as f32 * ui::tabs::WIN_TAB_MIN_WIDTH - track.viewport).max(0.0));
    }

    pub(super) fn tab_press(&mut self, index: usize) -> Task<Message> {
        if index >= self.tab_slots.len() || self.tab_slots[index].closing {
            return Task::none();
        }
        let merge_only = self.live_tab_count() == 1;
        if merge_only && (!self.sibling_windows || self.tab_transition_blocked()) {
            return Task::none();
        }
        let select_task = if index != self.active_tab_index() {
            let task = self.select_tab(index);
            if self.active_tab_index() != index {
                return task;
            }
            task
        } else {
            if self.document_busy() {
                return Task::none();
            }
            Task::none()
        };
        self.tab_drag = Some(TabDrag {
            id: self.tab_slots[index].id,
            start: None,
            current: None,
            grab_offset_x: None,
            moved: false,
            detached: false,
            merge_only,
            over: None,
            detach_morph: Tween::new(0.0),
        });
        Task::batch([
            select_task,
            super::native_window::set_window_movable_task(self.window_rt.id, false),
        ])
    }

    pub(super) fn tab_drag_move(&mut self, position: Point) -> Task<Message> {
        let Some(mut drag) = self.tab_drag else {
            return self.drag_ghost_task(false);
        };
        let Some(drag_index) = self.live_tab_index(drag.id) else {
            self.tab_drag = None;
            return self.drag_ghost_task(false);
        };
        drag.over = None;
        let start = *drag.start.get_or_insert(position);
        drag.current = Some(position);
        if drag.grab_offset_x.is_none()
            && let Some((_, x, width)) = ui::tabs::drag_slots(self)
                .into_iter()
                .find(|&(i, _, _)| i == drag_index)
        {
            drag.grab_offset_x = Some((position.x - x).clamp(0.0, width));
        }
        if !drag.moved && start.distance(position) >= TAB_DRAG_START_THRESHOLD {
            drag.moved = true;
            self.hovered_tab = None;
        }

        if drag.merge_only {
            if drag.moved {
                let rect = ui::tabs::bar_rect(self, self.window_size.width);
                let outside = distance_outside_rect(position, rect);
                if !drag.detached && outside > TAB_DETACH_DISTANCE {
                    drag.detached = true;
                    drag.detach_morph
                        .retarget(1.0, motion::duration::TAB_DETACH);
                } else if drag.detached && outside < TAB_REATTACH_DISTANCE {
                    drag.detached = false;
                    drag.detach_morph
                        .retarget(0.0, motion::duration::TAB_DETACH);
                }
            }
            self.tab_drag = Some(drag);
            return self.drag_ghost_task(drag.detached);
        }

        if drag.moved && self.live_tab_count() >= 2 {
            let rect = ui::tabs::bar_rect(self, self.window_size.width);
            let outside = distance_outside_rect(position, rect);
            if !drag.detached && outside > TAB_DETACH_DISTANCE {
                drag.detached = true;
                drag.detach_morph
                    .retarget(1.0, motion::duration::TAB_DETACH);
                self.tab_slots[drag_index]
                    .width
                    .retarget(0.0, motion::duration::TAB_DETACH);
            } else if drag.detached && outside < TAB_REATTACH_DISTANCE {
                drag.detached = false;
                drag.detach_morph
                    .retarget(0.0, motion::duration::TAB_DETACH);
                self.tab_slots[drag_index]
                    .width
                    .retarget(1.0, motion::duration::TAB_DETACH);
            }

            if !drag.detached {
                let slots = ui::tabs::drag_slots(self);
                if let Some(&(target_slot_idx, _, slot_w)) = slots
                    .iter()
                    .find(|&&(_, x, width)| position.x < x + width)
                    .or_else(|| slots.last())
                    && target_slot_idx != drag_index
                {
                    let moved_slot = self.tab_slots.remove(drag_index);
                    self.tab_slots.insert(target_slot_idx, moved_slot);

                    // FLIP slide animation: offset each displaced tab by its
                    // previous position delta and smoothly tween back to 0.0.
                    if drag_index < target_slot_idx {
                        for slot in &mut self.tab_slots[drag_index..target_slot_idx] {
                            if !slot.closing {
                                slot.slide_x.value += slot_w;
                                slot.slide_x.retarget(0.0, motion::duration::TAB_REORDER);
                            }
                        }
                    } else {
                        for slot in &mut self.tab_slots[(target_slot_idx + 1)..=drag_index] {
                            if !slot.closing {
                                slot.slide_x.value -= slot_w;
                                slot.slide_x.retarget(0.0, motion::duration::TAB_REORDER);
                            }
                        }
                    }

                    self.sync_instance_documents();
                }
            }
        }
        self.tab_drag = Some(drag);
        let show = self.tab_drag.as_ref().is_some_and(|drag| drag.detached);
        self.drag_ghost_task(show)
    }

    /// Follows the system cursor with the tear-off schematic once it leaves
    /// this window. A widget cannot paint outside its own window.
    pub(super) fn drag_ghost_task(&self, show: bool) -> Task<Message> {
        let title = if show {
            self.tab_drag
                .as_ref()
                .and_then(|drag| {
                    self.tab_slots
                        .iter()
                        .find(|slot| slot.id == drag.id)
                        .map(|slot| slot.title.clone())
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        super::native_window::sync_tab_drag_ghost_task(
            self.window_rt.id,
            title,
            self.palette.is_dark,
            show,
        )
    }

    pub(super) fn tab_drag_release(&mut self) -> Task<Message> {
        let restore_movable =
            super::native_window::set_window_movable_task(self.window_rt.id, true);
        let hide_ghost = self.drag_ghost_task(false);
        let Some(drag) = self.tab_drag.take() else {
            return Task::batch([restore_movable, hide_ghost]);
        };
        let Some(drag_index) = self.live_tab_index(drag.id) else {
            return Task::batch([restore_movable, hide_ghost]);
        };
        if drag.merge_only {
            // A captured release may arrive from the source even when the
            // native cursor is over another window. Use the host hit-test in
            // that case, but never create an additional window for a last tab.
            let drop = if drag.moved {
                Task::done(Message::DropSingleTab {
                    tab: drag.id,
                    to: drag.over.filter(|id| *id != self.window_rt.id),
                })
            } else {
                Task::none()
            };
            self.restore_detached_tab(drag.id);
            return Task::batch([restore_movable, hide_ghost, drop]);
        }
        if drag.detached {
            if let Some(over) = drag.over.filter(|id| *id != self.window_rt.id) {
                if let Some(slot) = self.tab_slots.get_mut(drag_index) {
                    slot.width.retarget(1.0, motion::duration::TAB_DETACH);
                }
                return Task::batch([
                    restore_movable,
                    hide_ghost,
                    Task::done(Message::MoveTab {
                        tab: drag.id,
                        to: over,
                    }),
                ]);
            }
            return Task::batch([
                restore_movable,
                hide_ghost,
                self.detach_tab_to_window(drag_index, drag.current),
            ]);
        }
        if drag.moved
            && let Some(cursor) = drag.current
            && let Some(grab_x) = drag.grab_offset_x
        {
            let slots = ui::tabs::drag_slots(self);
            if let (Some(&(_, first, _)), Some(&(_, last, last_width)), Some(&(_, x, width))) = (
                slots.first(),
                slots.last(),
                slots.iter().find(|&&(i, _, _)| i == drag_index),
            ) {
                let left = (cursor.x - grab_x).clamp(first, (last + last_width - width).max(first));
                let dx = left - x;
                if dx.abs() > 0.5
                    && let Some(slot) = self.tab_slots.get_mut(drag_index)
                {
                    slot.slide_x = Tween::new(dx);
                    slot.slide_x.retarget(0.0, motion::duration::TAB_REORDER);
                }
            }
        }
        if let Some(slot) = self.tab_slots.get_mut(drag_index)
            && !slot.closing
        {
            slot.width.retarget(1.0, motion::duration::TAB_DETACH);
        }
        self.reveal_active_tab();
        Task::batch([restore_movable, hide_ghost])
    }

    pub(super) fn cancel_single_tab_drag(&mut self) -> Option<Task<Message>> {
        let drag = self.tab_drag.filter(|drag| drag.merge_only)?;
        let hide_ghost = self.drag_ghost_task(false);
        self.tab_drag = None;
        self.restore_detached_tab(drag.id);
        Some(Task::batch([
            super::native_window::set_window_movable_task(self.window_rt.id, true),
            hide_ghost,
        ]))
    }

    /// The pointer entered another window in this process during a tab drag.
    pub(super) fn note_foreign_drag(&mut self, window: iced::window::Id, _at: Point) {
        let Some(mut drag) = self.tab_drag else {
            return;
        };
        if window == self.window_rt.id {
            return;
        }
        drag.over = Some(window);
        drag.moved = true;
        let id = drag.id;
        if !drag.detached && drag.merge_only {
            drag.detached = true;
            drag.detach_morph
                .retarget(1.0, motion::duration::TAB_DETACH);
        } else if !drag.detached && self.live_tab_count() >= 2 {
            drag.detached = true;
            drag.detach_morph
                .retarget(1.0, motion::duration::TAB_DETACH);
            if let Some(slot) = self
                .tab_slots
                .iter_mut()
                .find(|slot| slot.id == id && !slot.closing)
            {
                slot.width.retarget(0.0, motion::duration::TAB_DETACH);
            }
        }
        self.tab_drag = Some(drag);
    }

    fn detach_tab_to_window(&mut self, index: usize, at: Option<Point>) -> Task<Message> {
        if index >= self.tab_slots.len()
            || self.tab_slots[index].closing
            || self.live_tab_count() <= 1
        {
            if let Some(slot) = self.tab_slots.get_mut(index)
                && !slot.closing
            {
                slot.width.retarget(1.0, motion::duration::TAB_DETACH);
            }
            return Task::none();
        }
        if self.document_busy() {
            self.tab_slots[index]
                .width
                .retarget(1.0, motion::duration::TAB_DETACH);
            self.notify(
                self.language.pick(
                    "请等待当前操作完成后再拖出标签页",
                    "Please wait for the current operation to finish before detaching tabs",
                ),
                Tone::Info,
            );
            return Task::none();
        }

        // The host creates the window and moves this session only after that
        // window is ready. Until then the tab, including unsaved edits, stays here.
        let id = self.tab_slots[index].id;
        Task::done(Message::DetachTab { tab: id, at })
    }

    pub(crate) fn restore_detached_tab(&mut self, id: TabId) {
        if let Some(slot) = self
            .tab_slots
            .iter_mut()
            .find(|slot| slot.id == id && !slot.closing)
        {
            slot.width.retarget(1.0, motion::duration::TAB_DETACH);
        }
    }

    /// Registers `path` as a lazy background tab without switching away from
    /// the currently visible document (used for multi-file drag-and-drop
    /// batches, multi-file CLI launches, and "Merge All Windows").
    ///
    /// The PDFium engine thread and page tiles are deferred until the user
    /// selects the tab, avoiding memory spikes and PDFium mutex contention when
    /// opening many documents at once.
    pub(super) fn open_in_background_tab(&mut self, path: PathBuf) {
        if self.find_tab_by_path(&path).is_some() {
            return;
        }
        if self.document().is_none() && self.tab.opening.is_none() {
            self.open(path);
            return;
        }
        self.sync_active_tab_slot();
        let title = title_for_path(&path, None);
        let mut slot = TabSlot::active(title, Some(path));
        if !cfg!(test) && !self.tab_slots.is_empty() {
            slot.width.start(1.0, motion::duration::TAB_OPEN);
        }
        self.tab_slots.push(slot);
        self.sync_instance_documents();
    }

    /// Other processes only. The host moves tabs that already live in this
    /// process before calling this path-reopen fallback.
    pub(super) fn merge_all_windows(&mut self) -> Task<Message> {
        self.close_more_menu();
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

    pub(super) fn sync_instance_documents(&self) {
        if !self.window_rt.process_entry {
            return;
        }
        let mut paths = Vec::new();
        if let Some(doc) = self.document() {
            paths.push(doc.path.as_path());
        }
        if let Some(opening) = self.opening_path() {
            paths.push(opening);
        }
        let active = self.active_tab_index();
        for (idx, slot) in self.tab_slots.iter().enumerate() {
            if idx != active
                && !slot.closing
                && let Some(path) = slot.effective_path(&self.tab)
            {
                paths.push(path);
            }
        }
        crate::instance::set_open_documents(paths);
    }

    /// Focuses an already-open document matching `document_key`, switching to
    /// its tab when open in a dormant slot.
    pub(super) fn focus_open_document(&mut self, document_key: &str) -> bool {
        if self
            .document()
            .is_some_and(|doc| crate::instance::normalize_document_key(&doc.path) == document_key)
            || self
                .opening_path()
                .is_some_and(|path| crate::instance::normalize_document_key(path) == document_key)
        {
            return true;
        }
        let active = self.active_tab_index();
        if let Some(idx) = self.tab_slots.iter().enumerate().find_map(|(idx, slot)| {
            (idx != active)
                .then(|| slot.effective_path(&self.tab))
                .flatten()
                .filter(|path| crate::instance::normalize_document_key(path) == document_key)
                .map(|_| idx)
        }) {
            let _ = self.select_tab(idx);
            return true;
        }
        false
    }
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
pub(super) fn spawn_detached_window(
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
        cmd.arg(match style {
            theme::ChromeStyle::MacOs => "--chrome=mac",
            theme::ChromeStyle::Windows => "--chrome=win",
        });
    }
    if let Some(page) = page.filter(|&p| p > 1) {
        // Use `--page=<N>` as a single dash-prefixed token so macOS AppKit's
        // startup argv scanner never mistakes `<N>` for a positional filename.
        cmd.arg(format!("--page={page}"));
    }
    cmd.arg(path);
    cmd.spawn()?;
    Ok(())
}
