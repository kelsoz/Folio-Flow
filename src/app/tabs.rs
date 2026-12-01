//! UI-agnostic multi-tab document session state.
//!
//! Each open document tab owns a self-contained [`TabSession`] (including its
//! own [`Engine`] worker sharing the process-wide PDFium singleton, [`Viewer`]
//! tile/thumbnail caches & scroll position, page [`EditHistory`],
//! [`AnnotationState`], undo/redo timelines, and find state).
//!
//! The currently active tab lives directly in `App`'s fields so all existing
//! rendering, shortcut, and interaction paths operate without indirection;
//! switching tabs performs an O(1) swap with a dormant [`TabSlot::session`].
//! Any platform UI (macOS top capsule bar, or any future Windows bar / vertical
//! list / dropdown) consumes only `App::tab_entries()` and dispatches
//! `Message::SelectTab` / `Message::CloseTab` / `Message::StepTab`.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use crate::annotation::AnnotationState;
use crate::engine::{self, Engine};
use crate::motion::Tween;
use crate::ui::order::{EditHistory, PageOrder};
use crate::ui::viewer::Viewer;
use crate::ui::{organizer, sidebar};

use super::{Find, Opening, UndoEntry, ViewMode, navigation};

/// Active pointer drag gesture on a tab in the tab bar.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TabDrag {
    pub index: usize,
    pub start: Option<iced::Point>,
    pub current: Option<iced::Point>,
    /// Pointer offset from the dragged tab's left edge (in logical pixels) so
    /// the tab tracks the cursor smoothly during in-bar reordering.
    pub grab_offset_x: Option<f32>,
    pub moved: bool,
    pub detached: bool,
    /// Bidirectional morph progress (`0.0` = tab capsule, `1.0` = mini app window).
    pub detach_morph: Tween,
}

/// Complete dormant state of a non-active document tab.
pub(super) struct TabSession {
    pub engine: Engine,
    pub events: mpsc::Receiver<engine::Event>,
    pub viewer: Viewer,
    pub view_mode: ViewMode,
    pub order: PageOrder,
    pub edits: EditHistory,
    pub viewer_order: PageOrder,
    pub navigation: navigation::History,
    pub organizer: organizer::State,
    pub sidebar_tab: sidebar::Tab,
    pub annotation: AnnotationState,
    pub undo_timeline: Vec<UndoEntry>,
    pub redo_timeline: Vec<UndoEntry>,
    pub page_input: String,
    pub find: Find,
    pub opening: Option<Opening>,
    pub last_wanted: Option<(u64, engine::Wanted)>,
    pub reader_sidebar_open: bool,
    pub reading_suppressed: bool,
}

impl TabSession {
    pub fn is_dirty(&self) -> bool {
        self.viewer.document().is_some() && (self.edits.dirty() || self.annotation.is_dirty())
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
/// When `session` is `None`, this slot is the active tab whose live state
/// currently resides directly on `App`.
pub(crate) struct TabSlot {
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
    pub(super) session: Option<TabSession>,
}

impl TabSlot {
    pub fn active(title: impl Into<String>, path: Option<PathBuf>) -> Self {
        Self {
            title: title.into(),
            path,
            demo_dirty: false,
            width: Tween::new(1.0),
            slide_x: Tween::new(0.0),
            closing: false,
            session: None,
        }
    }

    pub(crate) fn demo(title: impl Into<String>, dirty: bool) -> Self {
        Self {
            title: title.into(),
            path: None,
            demo_dirty: dirty,
            width: Tween::new(1.0),
            slide_x: Tween::new(0.0),
            closing: false,
            session: None,
        }
    }

    pub fn is_dormant_dirty(&self) -> bool {
        self.session
            .as_ref()
            .map_or(self.demo_dirty, TabSession::is_dirty)
    }

    pub fn effective_path(&self) -> Option<&Path> {
        self.session
            .as_ref()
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
