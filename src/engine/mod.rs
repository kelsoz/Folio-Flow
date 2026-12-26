//! The document engine.
//!
//! PDFium is not thread safe, so a single worker thread owns the library and
//! the open document. The UI never blocks on it: it publishes what it would
//! like to have (tiles, thumbnails, text) and receives [`Event`]s as the
//! worker gets to them. Wanted lists are replaced wholesale on every viewport
//! change, which means work for content that has scrolled away is simply
//! never started.

mod bookmark_edit;
pub mod docx;
pub mod markdown;
pub mod print;
pub mod raster;
pub mod smart_compression;
pub mod table;
pub mod text;
mod worker;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub use text::{Anchor, Granularity, Link, PageText, Rect, Target};
#[cfg(windows)]
pub(crate) use worker::impose;

#[cfg(test)]
pub(crate) fn shared_pdfium() -> &'static pdfium_render::prelude::Pdfium {
    worker::pdfium()
        .as_ref()
        .expect("pdfium library available for test")
}

/// Edge length of a render tile in device pixels.
///
/// The renderer packs images into 2048² textures with a pixel of padding all
/// round, so sixteen tiles of 510 fill one exactly; at 512, only nine would
/// fit. A tile is also just under 1 MiB of RGBA, well below the renderer's
/// threshold for synchronous texture uploads, so tiles appear the frame
/// they arrive.
pub const TILE: u32 = 510;

/// Width in device pixels of page thumbnails.
pub const THUMBNAIL_WIDTH: u32 = 640;

/// A search stops after this many matches: beyond it nobody is stepping
/// through them, and the list would only cost memory.
pub const MATCH_LIMIT: usize = 20_000;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
// Count reads across all workers of one test, including replacement workers.
#[cfg(test)]
thread_local! {
    static DOCUMENT_LOADS: Arc<AtomicU64> = Arc::default();
}

fn next_request_id() -> u64 {
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn document_load_count() -> u64 {
    DOCUMENT_LOADS.with(|loads| loads.load(Ordering::Relaxed))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub page: u32,
    /// Device pixels per point, as `f32` bits so the key is hashable.
    pub scale: u32,
    pub col: u16,
    pub row: u16,
}

impl TileKey {
    pub fn scale(&self) -> f32 {
        f32::from_bits(self.scale)
    }
}

/// Size in device pixels of a page rendered at `scale` pixels per point.
pub fn page_pixels(size: PageSize, scale: f32) -> (u32, u32) {
    (
        ((size.width * scale).round() as u32).max(1),
        ((size.height * scale).round() as u32).max(1),
    )
}

/// Tightly packed RGBA8 pixels.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.width, self.height)
    }
}

/// Page dimensions in points, after rotation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub id: u64,
    pub title: String,
    pub depth: u16,
    pub page: Option<u32>,
}

/// Sort sibling subtrees by their destination page while keeping links without
/// local destinations in their existing slots. Never flatten hierarchy.
pub fn sort_outline_by_page(outline: &mut Vec<OutlineItem>) {
    fn siblings(items: &[OutlineItem]) -> Vec<OutlineItem> {
        if items.is_empty() {
            return Vec::new();
        }
        let depth = items[0].depth;
        let mut groups: Vec<Vec<OutlineItem>> = Vec::new();
        let mut start = 0;
        for i in 1..=items.len() {
            if i == items.len() || items[i].depth <= depth {
                let mut group = vec![items[start].clone()];
                group.extend(siblings(&items[start + 1..i]));
                groups.push(group);
                start = i;
            }
        }
        let mut sorted: Vec<_> = groups
            .iter()
            .filter(|g| g[0].page.is_some())
            .cloned()
            .collect();
        sorted.sort_by_key(|g| g[0].page);
        let mut sorted = sorted.into_iter();
        groups
            .into_iter()
            .flat_map(|g| {
                if g[0].page.is_some() {
                    sorted.next().unwrap()
                } else {
                    g
                }
            })
            .collect()
    }
    *outline = siblings(outline);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarkEdit {
    Rename {
        id: u64,
        title: String,
    },
    Delete {
        id: u64,
    },
    Add {
        id: u64,
        title: String,
        source_page: u32,
    },
}

#[derive(Debug)]
pub struct DocInfo {
    /// Identifies this load; events carry it so stale ones can be dropped.
    pub id: u64,
    /// Empty for an in-memory document until its first successful save.
    pub path: PathBuf,
    pub title: String,
    pub pages: Vec<PageSize>,
    pub outline: Vec<OutlineItem>,
}

#[cfg(windows)]
impl DocInfo {
    pub fn untitled(&self) -> bool {
        self.path.as_os_str().is_empty()
    }

    /// Use only for labels and file chooser suggestions, never as a source.
    pub fn suggested_path(&self) -> &std::path::Path {
        if self.untitled() {
            std::path::Path::new(&self.title)
        } else {
            &self.path
        }
    }
}

/// One occurrence of a search query.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub page: u32,
    /// Index of the first glyph, which orders the matches of a page.
    pub start: u32,
    /// One rectangle in page space per line the match touches.
    pub rects: Vec<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Export,
    Save,
    Extract,
    Compact,
    Raster,
}

#[derive(Debug)]
pub enum Event {
    Opened {
        request: u64,
        info: Arc<DocInfo>,
    },
    /// Lossless Folio Flow annotations extracted from the opened PDF's tagged Stamp layers.
    AnnotationsLoaded {
        doc: u64,
        loaded: crate::annotation::pdf_sync::LoadedDocumentAnnotations,
    },
    Edited {
        request: u64,
        info: Arc<DocInfo>,
    },
    Imported {
        request: u64,
        info: Arc<DocInfo>,
        first_source: u32,
        count: u32,
        slot: u32,
    },
    EditFailed {
        request: u64,
        doc: u64,
        error: String,
    },
    /// Pages copied out of a live document for pasting into this or another document.
    PagesCopied {
        request: u64,
        pages: u32,
        pdf: Result<Vec<u8>, String>,
    },
    /// Opening a PDF failed because it requires a password (or the supplied
    /// password was rejected).
    PasswordRequired {
        request: u64,
        path: PathBuf,
        wrong_password: bool,
    },
    OpenFailed {
        request: u64,
        path: PathBuf,
        error: String,
    },
    Tile {
        doc: u64,
        key: TileKey,
        bitmap: Bitmap,
        lcd_text: bool,
    },
    Thumbnail {
        doc: u64,
        page: u32,
        bitmap: Bitmap,
    },
    Text {
        doc: u64,
        page: u32,
        text: Arc<PageText>,
    },
    Progress {
        request: u64,
        kind: JobKind,
        done: u32,
        total: u32,
    },
    Copied(String),
    /// The matches of one page. Pages arrive in the order they are searched,
    /// which starts from the page the search was asked from.
    Matches {
        doc: u64,
        search: u64,
        matches: Vec<Match>,
    },
    /// Every page has been searched, or the search hit [`MATCH_LIMIT`].
    SearchDone {
        doc: u64,
        search: u64,
        capped: bool,
    },
    Exported {
        request: u64,
        path: PathBuf,
    },
    RasterEstimated {
        doc: u64,
        request: u64,
        bytes: Result<u64, String>,
    },
    SmartPrepared {
        doc: u64,
        request: u64,
        prepared: Arc<smart_compression::Prepared>,
    },
    Saved {
        request: u64,
        info: Arc<DocInfo>,
        path: PathBuf,
    },
    Extracted {
        request: u64,
        path: PathBuf,
        pages: u32,
    },
    Compacted {
        request: u64,
        path: PathBuf,
        before: u64,
        after: u64,
        replaced: bool,
    },
    JobFailed {
        request: u64,
        kind: JobKind,
        error: String,
    },
}

/// Events emitted by an independent `"pdf-print"` thread.
#[derive(Debug)]
pub enum PrintEvent {
    Progress { request: u64, done: u32, total: u32 },
    Finished { request: u64, cancelled: bool },
    Failed { request: u64, error: String },
}

/// Content the UI is missing, most urgent first.
#[derive(Debug, Default, PartialEq)]
pub struct Wanted {
    /// How many tiles of the document the UI had taken in when it drew this
    /// up. A tile sent since then is on its way and is not rendered again;
    /// one sent before and wanted all the same has been dropped, and is.
    pub received: u64,
    pub tiles: Vec<TileKey>,
    pub texts: Vec<u32>,
    pub thumbnails: Vec<u32>,
}

/// Says what a document will be asked for first, given its description. The
/// worker runs it as soon as the document is loaded and starts on the
/// answer, without waiting to hear from the UI.
pub type Plan = Box<dyn FnOnce(&Arc<DocInfo>) -> Wanted + Send>;

pub(crate) struct Open {
    pub request: u64,
    pub path: PathBuf,
    pub password: Option<String>,
    pub plan: Option<Plan>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CopyRequest {
    pub from: Anchor,
    pub to: Anchor,
    pub granularity: Granularity,
}

pub(crate) struct SearchRequest {
    pub id: u64,
    pub query: String,
    pub from: u32,
}

/// Normalized crop rectangle in baseline visual page space (top-left origin, `0.0..=1.0`).
#[derive(Debug, Clone, Copy)]
pub struct NormalizedCrop {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl NormalizedCrop {
    pub const FULL: Self = Self {
        x0: 0.0,
        y0: 0.0,
        x1: 1.0,
        y1: 1.0,
    };

    pub const MIN_SPAN: f32 = 0.02;

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        let clamp = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let (x0, x1) = (clamp(x0.min(x1)), clamp(x0.max(x1)));
        let (y0, y1) = (clamp(y0.min(y1)), clamp(y0.max(y1)));
        Self { x0, y0, x1, y1 }
    }

    pub fn is_full(self) -> bool {
        self.x0 <= 1e-4 && self.y0 <= 1e-4 && self.x1 >= 1.0 - 1e-4 && self.y1 >= 1.0 - 1e-4
    }

    pub fn is_valid(self) -> bool {
        self.x0.is_finite()
            && self.y0.is_finite()
            && self.x1.is_finite()
            && self.y1.is_finite()
            && self.x0 >= 0.0
            && self.y0 >= 0.0
            && self.x1 <= 1.0
            && self.y1 <= 1.0
            && (self.x1 - self.x0) >= Self::MIN_SPAN
            && (self.y1 - self.y0) >= Self::MIN_SPAN
    }

    /// Maps a visual crop rectangle drawn on a page rotated by `clockwise_turns`
    /// (0..4) back into the unrotated baseline visual page space.
    pub fn unrotate(self, clockwise_turns: u8) -> Self {
        match clockwise_turns % 4 {
            0 => self,
            1 => Self::new(self.y0, 1.0 - self.x1, self.y1, 1.0 - self.x0),
            2 => Self::new(1.0 - self.x1, 1.0 - self.y1, 1.0 - self.x0, 1.0 - self.y0),
            _ => Self::new(1.0 - self.y1, self.x0, 1.0 - self.y0, self.x1),
        }
    }

    /// Composes a new baseline-oriented crop rectangle `inner` inside `self`.
    pub fn compose(self, inner: Self) -> Self {
        let w = self.x1 - self.x0;
        let h = self.y1 - self.y0;
        Self::new(
            self.x0 + w * inner.x0,
            self.y0 + h * inner.y0,
            self.x0 + w * inner.x1,
            self.y0 + h * inner.y1,
        )
    }

    fn key(self) -> [u32; 4] {
        [
            self.x0.to_bits(),
            self.y0.to_bits(),
            self.x1.to_bits(),
            self.y1.to_bits(),
        ]
    }
}

impl PartialEq for NormalizedCrop {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for NormalizedCrop {}

#[derive(Debug, Clone)]
pub(crate) struct EditRequest {
    pub doc: u64,
    pub sources: Vec<u32>,
    pub rotations: Vec<(u32, u8)>,
    pub crops: Vec<(u32, NormalizedCrop)>,
}

#[derive(Debug, Clone)]
pub(crate) enum ImportSource {
    Files(Vec<PathBuf>),
    /// A PDF already reduced to the pages being inserted, such as a clipboard copy.
    PdfBytes(Vec<u8>),
    Blank {
        width_pt: f32,
        height_pt: f32,
    },
    ClonePage {
        source: u32,
        rotation: u8,
    },
    /// Duplicate `source` and crop the original and the copy into two pages.
    SplitPage {
        source: u32,
        first: NormalizedCrop,
        second: NormalizedCrop,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct ImportRequest {
    pub edit: EditRequest,
    pub source: ImportSource,
    pub slot: u32,
}

pub(crate) enum Job {
    #[cfg(windows)]
    PrintPreview {
        preview: print::preview::Request,
        reply: iced::futures::channel::oneshot::Sender<Result<Bitmap, String>>,
    },
    #[cfg(windows)]
    Snapshot {
        doc: u64,
        reply: std::sync::mpsc::Sender<Result<Vec<u8>, String>>,
    },
    Raster {
        request: u64,
        dest: PathBuf,
        settings: raster::Settings,
        pages: Option<Vec<u32>>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    },
    Estimate {
        request: u64,
        settings: raster::Settings,
    },
    Export {
        request: u64,
        dest: PathBuf,
        pages: Option<Vec<u32>>,
    },
    Print {
        request: u64,
        target: print::Target,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        emit: Arc<dyn Fn(PrintEvent) + Send + Sync + 'static>,
    },
    Save {
        request: u64,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<BookmarkEdit>,
        bookmark_use_source: bool,
    },
    Extract {
        request: u64,
        dest: PathBuf,
        pages: Vec<u32>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    },
    SmartPrepare {
        request: u64,
        preset: smart_compression::Preset,
        use_source: bool,
        annotations: crate::annotation::rasterize::AnnotationExportSnapshot,
        cancel: Arc<AtomicBool>,
        bookmarks: Vec<BookmarkEdit>,
    },
    PublishSmart {
        request: u64,
        dest: PathBuf,
        prepared: Arc<smart_compression::Prepared>,
    },
    Compact {
        request: u64,
        dest: PathBuf,
        smart: Option<(smart_compression::Preset, bool)>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<BookmarkEdit>,
        bookmark_use_source: bool,
    },
}

#[derive(Default)]
pub(crate) struct Queue {
    pub open: Option<Open>,
    pub close: bool,
    pub edit: Option<(u64, EditRequest)>,
    pub import: Option<(u64, ImportRequest)>,
    /// `(request, document, display slots, annotations)` for a clipboard page copy.
    pub page_copy: Option<(
        u64,
        u64,
        Vec<u32>,
        Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    )>,
    /// The document `wanted` was drawn up for.
    pub doc: u64,
    pub wanted: Wanted,
    pub copy: Option<CopyRequest>,
    pub search: Option<SearchRequest>,
    pub jobs: VecDeque<Job>,
    pub shutdown: bool,
}

pub(crate) struct Shared {
    #[cfg(test)]
    document_loads: Arc<AtomicU64>,
    pub queue: Mutex<Queue>,
    pub wake: Condvar,
    pub lcd_text: AtomicBool,
}

/// Handle to the worker thread. Cheap to clone; the worker stops when the
/// last handle is dropped.
#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
    _guard: Arc<Guard>,
}

struct Guard(Arc<Shared>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.0.queue.lock() {
            queue.shutdown = true;
        }
        self.0.wake.notify_all();
    }
}

impl Engine {
    #[cfg(windows)]
    pub fn print_preview(
        &self,
        preview: print::preview::Request,
    ) -> iced::futures::channel::oneshot::Receiver<Result<Bitmap, String>> {
        let (reply, receiver) = iced::futures::channel::oneshot::channel();
        self.with_queue(move |queue| {
            queue
                .jobs
                .retain(|job| !matches!(job, Job::PrintPreview { .. }));
            if !queue.close && queue.doc == preview.doc {
                queue.jobs.push_back(Job::PrintPreview { preview, reply });
            }
        });
        receiver
    }

    /// Starts the worker. `emit` is called on the worker thread.
    pub fn spawn(emit: impl Fn(Event) + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            #[cfg(test)]
            document_loads: DOCUMENT_LOADS.with(Arc::clone),
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            lcd_text: AtomicBool::new(false),
        });

        std::thread::Builder::new()
            .name("pdf-engine".into())
            .spawn({
                let shared = shared.clone();
                move || worker::run(shared, Box::new(emit))
            })
            .expect("spawn engine thread");

        Self {
            _guard: Arc::new(Guard(shared.clone())),
            shared,
        }
    }

    fn with_queue(&self, f: impl FnOnce(&mut Queue)) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            f(&mut queue);
        }
        self.shared.wake.notify_one();
    }

    /// Toggles PDFium's `FPDF_LCD_TEXT` subpixel font rendering for future page tiles.
    pub fn set_lcd_text(&self, enabled: bool) -> bool {
        let changed = self.shared.lcd_text.swap(enabled, Ordering::Relaxed) != enabled;
        if changed {
            self.shared.wake.notify_one();
        }
        changed
    }

    /// Opens a document. Existing work is cancelled only after the replacement
    /// loads successfully. With a `plan`, rendering starts before
    /// [`Event::Opened`] is answered.
    pub fn open(&self, path: PathBuf, plan: Option<Plan>) -> u64 {
        self.open_with_password(path, None, plan)
    }

    /// Opens a document using an optional password for encrypted PDFs.
    /// Existing work is cancelled only after the replacement loads
    /// successfully.
    pub fn open_with_password(
        &self,
        path: PathBuf,
        password: Option<String>,
        plan: Option<Plan>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.close = false;
            queue.open = Some(Open {
                request,
                path,
                password,
                plan,
            });
        });
        request
    }

    /// Closes the active document session and releases its file handle while
    /// keeping the worker alive for future documents.
    pub fn close(&self) {
        self.with_queue(|queue| {
            queue.open = None;
            queue.close = true;
            queue.wanted = Wanted::default();
            queue.copy = None;
            queue.search = None;
            queue.edit = None;
            queue.import = None;
            queue.page_copy = None;
            queue.jobs.clear();
        });
    }

    /// Replaces the set of content the UI is missing from document `doc`.
    /// Ignored if that is no longer the document open.
    pub fn want(&self, doc: u64, wanted: Wanted) {
        self.with_queue(|queue| {
            queue.doc = doc;
            queue.wanted = wanted;
        });
    }

    /// Extracts the text between two anchors (in document order); answers
    /// with [`Event::Copied`].
    pub fn copy(&self, from: Anchor, to: Anchor, granularity: Granularity) {
        self.with_queue(|queue| {
            queue.copy = Some(CopyRequest {
                from,
                to,
                granularity,
            });
        });
    }

    /// Searches the document for `query`, starting at page `from` and
    /// wrapping round; answers with [`Event::Matches`] as pages turn some up
    /// and [`Event::SearchDone`] at the end, each carrying `id`. Replaces any
    /// search still running, and a blank query only does that.
    pub fn search(&self, id: u64, query: String, from: u32) {
        self.with_queue(|queue| queue.search = Some(SearchRequest { id, query, from }));
    }

    /// Copies the given display slots out of the open document into a standalone PDF.
    pub fn copy_pages_pdf(
        &self,
        doc: u64,
        pages: Vec<u32>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| queue.page_copy = Some((request, doc, pages, annotations)));
        request
    }

    pub fn import_pages(&self, request: ImportRequest) -> u64 {
        let id = next_request_id();
        self.with_queue(|queue| queue.import = Some((id, request)));
        id
    }

    pub fn insert_blank_page(
        &self,
        edit: EditRequest,
        slot: u32,
        width_pt: f32,
        height_pt: f32,
    ) -> u64 {
        self.import_pages(ImportRequest {
            edit,
            source: ImportSource::Blank {
                width_pt,
                height_pt,
            },
            slot,
        })
    }

    pub fn split_page(
        &self,
        edit: EditRequest,
        source: u32,
        slot: u32,
        first: NormalizedCrop,
        second: NormalizedCrop,
    ) -> u64 {
        self.import_pages(ImportRequest {
            edit,
            source: ImportSource::SplitPage {
                source,
                first,
                second,
            },
            slot,
        })
    }

    pub fn clone_page(&self, edit: EditRequest, source: u32, rotation: u8, slot: u32) -> u64 {
        self.import_pages(ImportRequest {
            edit,
            source: ImportSource::ClonePage { source, rotation },
            slot,
        })
    }

    pub fn apply_edit(&self, request: EditRequest) -> u64 {
        let id = next_request_id();
        self.with_queue(|queue| queue.edit = Some((id, request)));
        id
    }

    #[cfg(test)]
    pub fn export_raster(&self, dest: PathBuf, settings: raster::Settings) -> u64 {
        self.export_raster_pages(dest, settings, None)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn export_raster_pages(
        &self,
        dest: PathBuf,
        settings: raster::Settings,
        pages: Option<Vec<u32>>,
    ) -> u64 {
        self.export_raster_with_annotations(dest, settings, pages, None)
    }

    pub fn export_raster_with_annotations(
        &self,
        dest: PathBuf,
        settings: raster::Settings,
        pages: Option<Vec<u32>>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Raster {
                request,
                dest,
                settings,
                pages,
                annotations,
            })
        });
        request
    }

    pub fn estimate_raster(&self, request: u64, settings: raster::Settings) {
        self.with_queue(|queue| {
            queue
                .jobs
                .retain(|job| !matches!(job, Job::Estimate { .. }));
            queue.jobs.push_back(Job::Estimate { request, settings });
        });
    }

    pub fn export_markdown(&self, dest: PathBuf) -> u64 {
        self.export_markdown_pages(dest, None)
    }

    pub fn export_markdown_pages(&self, dest: PathBuf, pages: Option<Vec<u32>>) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Export {
                request,
                dest,
                pages,
            })
        });
        request
    }

    #[allow(dead_code)]
    pub fn print(
        &self,
        target: print::Target,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        emit: impl Fn(PrintEvent) + Send + Sync + 'static,
    ) -> u64 {
        self.print_with_annotations(target, None, cancel, emit)
    }

    pub fn print_with_annotations(
        &self,
        target: print::Target,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        emit: impl Fn(PrintEvent) + Send + Sync + 'static,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Print {
                request,
                target,
                annotations,
                cancel,
                emit: Arc::new(emit),
            })
        });
        request
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn save(&self, dest: PathBuf) -> u64 {
        self.save_with_annotations(dest, None)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn save_with_annotations(
        &self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> u64 {
        self.save_with_edits(dest, annotations, Vec::new(), false)
    }

    pub fn save_with_edits(
        &self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<BookmarkEdit>,
        bookmark_use_source: bool,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Save {
                request,
                dest,
                annotations,
                bookmarks,
                bookmark_use_source,
            })
        });
        request
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn extract(&self, dest: PathBuf, pages: Vec<u32>) -> u64 {
        self.extract_with_annotations(dest, pages, None)
    }

    pub fn extract_with_annotations(
        &self,
        dest: PathBuf,
        pages: Vec<u32>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Extract {
                request,
                dest,
                pages,
                annotations,
            })
        });
        request
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn compact(&self, dest: PathBuf) -> u64 {
        self.compact_with_annotations(dest, None)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn smart_prepare(
        &self,
        preset: smart_compression::Preset,
        use_source: bool,
        annotations: crate::annotation::rasterize::AnnotationExportSnapshot,
        cancel: Arc<AtomicBool>,
    ) -> u64 {
        self.smart_prepare_with_edits(preset, use_source, annotations, cancel, Vec::new())
    }
    pub fn smart_prepare_with_edits(
        &self,
        preset: smart_compression::Preset,
        use_source: bool,
        annotations: crate::annotation::rasterize::AnnotationExportSnapshot,
        cancel: Arc<AtomicBool>,
        bookmarks: Vec<BookmarkEdit>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::SmartPrepare {
                request,
                preset,
                use_source,
                annotations,
                cancel,
                bookmarks,
            })
        });
        request
    }

    pub fn publish_smart(&self, dest: PathBuf, prepared: Arc<smart_compression::Prepared>) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::PublishSmart {
                request,
                dest,
                prepared,
            })
        });
        request
    }

    pub fn smart_compress_with_edits(
        &self,
        dest: PathBuf,
        preset: smart_compression::Preset,
        use_source: bool,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<BookmarkEdit>,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Compact {
                request,
                dest,
                smart: Some((preset, use_source)),
                annotations,
                bookmarks,
                bookmark_use_source: use_source,
            })
        });
        request
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn compact_with_annotations(
        &self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> u64 {
        self.compact_with_edits(dest, annotations, Vec::new(), false)
    }
    pub fn compact_with_edits(
        &self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<BookmarkEdit>,
        bookmark_use_source: bool,
    ) -> u64 {
        let request = next_request_id();
        self.with_queue(|queue| {
            queue.jobs.push_back(Job::Compact {
                request,
                dest,
                smart: None,
                annotations,
                bookmarks,
                bookmark_use_source,
            })
        });
        request
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    use super::*;

    pub(crate) struct Fixture {
        pub engine: Engine,
        pub events: Receiver<Event>,
        pub doc: Arc<DocInfo>,
    }

    impl Fixture {
        pub fn want(&self, wanted: Wanted) {
            self.engine.want(self.doc.id, wanted);
        }

        /// Waits for the first event `pick` accepts.
        pub fn wait<T>(&self, mut pick: impl FnMut(Event) -> Option<T>) -> T {
            loop {
                let event = self
                    .events
                    .recv_timeout(Duration::from_secs(20))
                    .expect("engine answered in time");

                if let Event::OpenFailed { error, .. } | Event::JobFailed { error, .. } = &event {
                    panic!("engine reported: {error}");
                }
                if let Event::EditFailed { error, .. } = &event {
                    panic!("engine reported: {error}");
                }

                if let Some(value) = pick(event) {
                    return value;
                }
            }
        }
    }

    /// The sample document, written out where the engine can open it. The
    /// bytes are embedded so the tests also run on a machine other than the
    /// one that built them.
    pub(crate) fn fixture_path() -> PathBuf {
        static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

        PATH.get_or_init(|| {
            let path =
                std::env::temp_dir().join(format!("folio-fixture-{}.pdf", std::process::id()));

            std::fs::write(&path, include_bytes!("../../tests/fixtures/sample.pdf"))
                .expect("write fixture");
            path
        })
        .clone()
    }

    pub(crate) fn geometry_fixture_path() -> PathBuf {
        static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

        PATH.get_or_init(|| {
            let path = std::env::temp_dir()
                .join(format!("folio-geometry-fixture-{}.pdf", std::process::id()));

            std::fs::write(&path, include_bytes!("../../tests/fixtures/geometry.pdf"))
                .expect("write geometry fixture");
            path
        })
        .clone()
    }

    pub(crate) fn open_fixture() -> Fixture {
        open_path(fixture_path())
    }

    pub(crate) fn open_path(path: PathBuf) -> Fixture {
        let (sender, events) = mpsc::channel();
        let engine = Engine::spawn(move |event| {
            let _ = sender.send(event);
        });

        engine.open(path, None);

        let mut fixture = Fixture {
            engine,
            events,
            doc: Arc::new(DocInfo {
                id: 0,
                path: PathBuf::new(),
                title: String::new(),
                pages: Vec::new(),
                outline: Vec::new(),
            }),
        };

        fixture.doc = fixture.wait(|event| match event {
            Event::Opened { info: doc, .. } => Some(doc),
            _ => None,
        });

        fixture
    }

    // A synthetic two-page encrypted PDF, no user data. Hex-encoded to keep the
    // test independent of external tools and temporary fixture paths.
    const ENCRYPTED_FIXTURE: &str = concat!(
        "255044462d312e330a25e2e3cfd30a312030206f626a0a3c3c0a2f50726f6475636572203c363764356664623166353e0a2f",
        "5469746c65203c3434643565336131666238373661663661363332336166626566363062656561383136313239386561633e",
        "0a3e3e0a656e646f626a0a322030206f626a0a3c3c0a2f54797065202f50616765730a2f436f756e7420320a2f4b69647320",
        "5b203420302052203520302052205d0a3e3e0a656e646f626a0a332030206f626a0a3c3c0a2f54797065202f436174616c6f",
        "670a2f50616765732032203020520a3e3e0a656e646f626a0a342030206f626a0a3c3c0a2f54797065202f506167650a2f52",
        "65736f7572636573203c3c0a3e3e0a2f4d65646961426f78205b20302e3020302e302031303020323030205d0a2f50617265",
        "6e742032203020520a3e3e0a656e646f626a0a352030206f626a0a3c3c0a2f54797065202f506167650a2f5265736f757263",
        "6573203c3c0a3e3e0a2f4d65646961426f78205b20302e3020302e302031333020323230205d0a2f506172656e7420322030",
        "20520a3e3e0a656e646f626a0a362030206f626a0a3c3c0a2f5620320a2f5220330a2f4c656e677468203132380a2f502034",
        "3239343936373239320a2f46696c746572202f5374616e646172640a2f4f203c306330333830383965396231356165343634",
        "643334626131336137656564323933333963303731383339316165373038373763323837326263616264633463663e0a2f55",
        "203c643265366437303433306135326137643438313063613066396636336536663732386266346535653465373538613431",
        "363430303465353666666661303130383e0a3e3e0a656e646f626a0a787265660a3020370a30303030303030303030203635",
        "3533352066200a30303030303030303135203030303030206e200a30303030303030313131203030303030206e200a303030",
        "30303030313736203030303030206e200a30303030303030323235203030303030206e200a30303030303030333139203030",
        "303030206e200a30303030303030343133203030303030206e200a747261696c65720a3c3c0a2f53697a6520370a2f526f6f",
        "742033203020520a2f496e666f2031203020520a2f4944205b203c6432373232623736303232613530643064663534666435",
        "3565646639316330363e203c64323732326237363032326135306430646635346664353565646639316330363e205d0a2f45",
        "6e63727970742036203020520a3e3e0a7374617274787265660a3632380a2525454f460a",
    );
    pub(crate) fn encrypted_fixture_bytes() -> Vec<u8> {
        ENCRYPTED_FIXTURE
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn password_unlock_retries_and_preserves_original_until_save() {
        let path = std::env::temp_dir().join(format!("folio-encrypted-{}.pdf", std::process::id()));
        let dest = path.with_file_name(format!("folio-unlocked-{}.pdf", std::process::id()));
        let bytes = encrypted_fixture_bytes();
        std::fs::write(&path, &bytes).unwrap();
        let (sender, events) = mpsc::channel();
        let engine = Engine::spawn(move |event| {
            let _ = sender.send(event);
        });
        for (password, wrong) in [(None, false), (Some("wrong".to_owned()), true)] {
            let req = engine.open_with_password(path.clone(), password, None);
            assert!(
                matches!(events.recv_timeout(Duration::from_secs(20)).unwrap(),
                Event::PasswordRequired { request, path: actual, wrong_password } if request == req && actual == path && wrong_password == wrong)
            );
        }
        let req = engine.open_with_password(path.clone(), Some("folio-test".to_owned()), None);
        let info = match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Opened { request, info } if request == req => info,
            other => panic!("unexpected unlock result: {other:?}"),
        };
        assert_eq!(info.pages.len(), 2);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let fixture = Fixture {
            engine,
            events,
            doc: info.clone(),
        };
        fixture.engine.apply_edit(EditRequest {
            doc: info.id,
            sources: vec![1, 0],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info, .. } => Some(info),
            _ => None,
        });
        assert_eq!(edited.pages[0].width, 130.0);
        fixture.engine.save(dest.clone());
        fixture.wait(|event| match event {
            Event::Saved { path, .. } if path == dest => Some(()),
            _ => None,
        });
        drop(fixture);
        let reopened = open_path(dest.clone());
        assert_eq!(reopened.doc.pages[0].width, 130.0);
        drop(reopened);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(dest).unwrap();
    }

    fn disposable_fixture() -> PathBuf {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("folio-edit-{}-{sequence}.pdf", std::process::id()));
        std::fs::write(&path, include_bytes!("../../tests/fixtures/sample.pdf"))
            .expect("write disposable fixture");
        path
    }

    fn page_text(fixture: &Fixture, doc: &DocInfo, page: u32) -> String {
        fixture.engine.want(
            doc.id,
            Wanted {
                texts: vec![page],
                ..Wanted::default()
            },
        );
        fixture
            .wait(|event| match event {
                Event::Text {
                    page: answered,
                    text,
                    ..
                } if answered == page => Some(text),
                _ => None,
            })
            .text(0..u32::MAX)
    }

    #[test]
    fn describes_the_document() {
        let fixture = open_fixture();
        let doc = &fixture.doc;

        assert_eq!(doc.title, "Sample Document");
        assert_eq!(doc.pages.len(), 3);
        assert_eq!(
            doc.pages[0],
            PageSize {
                width: 612.0,
                height: 792.0
            }
        );

        let outline: Vec<_> = doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();

        assert_eq!(
            outline,
            [("Introduction", 0, Some(0)), ("Results", 0, Some(1))]
        );
    }

    #[test]
    fn edits_reorder_rotate_and_delete_pages() {
        let fixture = open_fixture();
        let original = fixture.doc.clone();
        let texts: Vec<_> = (0..3)
            .map(|page| page_text(&fixture, &original, page))
            .collect();

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 0],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info: doc, .. } => Some(doc),
            _ => None,
        });

        assert_eq!(edited.pages.len(), 2);
        assert_eq!(page_text(&fixture, &edited, 0), texts[2]);
        assert_eq!(page_text(&fixture, &edited, 1), texts[0]);
        let outline: Vec<_> = edited
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(outline, [("Introduction", 0, Some(1))]);
    }

    #[test]
    fn saves_over_the_open_pdf_and_reopens_it() {
        let path = disposable_fixture();
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 1, 0],
            rotations: vec![(2, 1)],
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info: doc, .. } => Some(doc),
            _ => None,
        });
        let expected = page_text(&fixture, &edited, 0);

        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved {
                info, path: saved, ..
            } => {
                assert_eq!(saved, path);
                Some(info)
            }
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path);
        assert_eq!(reopened.doc.pages.len(), 3);
        assert!(reopened.doc.pages[0].width > reopened.doc.pages[0].height);
        assert_eq!(page_text(&reopened, &reopened.doc, 0), expected);
    }

    #[test]
    fn rotation_save_preserves_document_metadata() {
        let path = disposable_fixture();
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();
        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: (0..original.pages.len() as u32).collect(),
            rotations: vec![(0, 1)],
            crops: Vec::new(),
        });
        fixture.wait(|event| match event {
            Event::Edited { .. } => Some(()),
            _ => None,
        });
        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path);
        assert_eq!(reopened.doc.title, "Sample Document");
        let outline: Vec<_> = reopened
            .doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(
            outline,
            [("Introduction", 0, Some(0)), ("Results", 0, Some(1))]
        );
    }

    #[test]
    fn delete_and_reorder_save_preserves_remaining_bookmarks() {
        let path = disposable_fixture();
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();
        let introduction = page_text(&fixture, &original, 0);

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 0],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info: doc, .. } => Some(doc),
            _ => None,
        });
        let edited_outline: Vec<_> = edited
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(edited_outline, [("Introduction", 0, Some(1))]);

        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path);
        let outline: Vec<_> = reopened
            .doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(outline, edited_outline);
        assert_eq!(page_text(&reopened, &reopened.doc, 1), introduction);
    }

    #[test]
    fn reorder_only_save_keeps_bookmarks_on_original_pages() {
        let path = disposable_fixture();
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();
        let introduction = page_text(&fixture, &original, 0);
        let results = page_text(&fixture, &original, 1);

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 1, 0],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        fixture.wait(|event| match event {
            Event::Edited { .. } => Some(()),
            _ => None,
        });
        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path);
        assert_eq!(reopened.doc.title, "Sample Document");
        let outline: Vec<_> = reopened
            .doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(
            outline,
            [("Introduction", 0, Some(2)), ("Results", 0, Some(1))]
        );
        assert_eq!(page_text(&reopened, &reopened.doc, 2), introduction);
        assert_eq!(page_text(&reopened, &reopened.doc, 1), results);
    }

    #[test]
    fn insert_pdf_save_shifts_original_bookmarks() {
        let path = disposable_fixture();
        let import_path = {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let import = std::env::temp_dir().join(format!(
                "folio-insert-src-{}-{sequence}.pdf",
                std::process::id()
            ));
            std::fs::write(&import, include_bytes!("../../tests/fixtures/sample.pdf"))
                .expect("write insert source");
            import
        };
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();
        let introduction = page_text(&fixture, &original, 0);
        let results = page_text(&fixture, &original, 1);

        fixture.engine.import_pages(ImportRequest {
            edit: EditRequest {
                doc: original.id,
                sources: vec![0, 1, 2],
                rotations: Vec::new(),
                crops: Vec::new(),
            },
            source: ImportSource::Files(vec![import_path]),
            slot: 1,
        });
        let imported = fixture.wait(|event| match event {
            Event::Imported { info: doc, .. } => Some(doc),
            _ => None,
        });
        let imported_outline: Vec<_> = imported
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(
            imported_outline,
            [("Introduction", 0, Some(0)), ("Results", 0, Some(4))]
        );

        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path);
        let outline: Vec<_> = reopened
            .doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(outline, imported_outline);
        assert_eq!(page_text(&reopened, &reopened.doc, 0), introduction);
        assert_eq!(page_text(&reopened, &reopened.doc, 4), results);
    }

    #[test]
    fn opening_hides_empty_leaf_bookmarks_but_keeps_empty_parents() {
        let path = {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "folio-empty-outline-{}-{sequence}.pdf",
                std::process::id()
            ));
            std::fs::write(&path, nested_outline_pdf()).expect("write outline fixture");
            path
        };
        let fixture = open_path(path);
        let outline: Vec<_> = fixture
            .doc
            .outline
            .iter()
            .map(|item| (item.title.as_str(), item.depth, item.page))
            .collect();
        assert_eq!(outline, [("Chapter", 0, None), ("Section", 1, Some(0))]);
    }

    fn nested_outline_pdf() -> Vec<u8> {
        assemble_pdf(&[
            b"<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>".as_slice(),
            b"<< /Type /Pages /Kids [4 0 R] /Count 1 >>",
            b"<< /Type /Outlines /First 5 0 R /Last 7 0 R /Count 2 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
            b"<< /Title (Chapter) /Parent 3 0 R /First 6 0 R /Last 6 0 R /Next 7 0 R /Count 1 >>",
            b"<< /Title (Section) /Parent 5 0 R /Dest [4 0 R /Fit] >>",
            b"<< /Title (Orphan) /Parent 3 0 R /Prev 5 0 R >>",
        ])
    }

    fn assemble_pdf(objects: &[&[u8]]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (index, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            let number = index + 1;
            out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n").as_bytes(),
        );
        out.extend_from_slice(b"%%EOF\n");
        out
    }

    #[test]
    #[cfg(windows)]
    fn save_as_to_the_current_path_alias_replaces_the_open_document() {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "folio-save-as-alias-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("alias")).unwrap();
        let mut fixture = open_fixture();
        let saved = root.join("saved.pdf");

        fixture.engine.save(saved.clone());
        let info = fixture.wait(|event| match event {
            Event::Saved { info, path, .. } => {
                assert_eq!(path, saved);
                Some(info)
            }
            _ => None,
        });
        assert_eq!(info.path, saved);
        fixture.doc = info;

        let alias = root.join("alias").join("..").join("saved.pdf");
        assert_eq!(
            std::fs::canonicalize(&alias).unwrap(),
            std::fs::canonicalize(&saved).unwrap()
        );
        fixture.engine.save(alias.clone());
        fixture.wait(|event| match event {
            Event::Saved { path, .. } => {
                assert_eq!(path, alias);
                Some(())
            }
            _ => None,
        });

        drop(fixture);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saves_as_and_extracts_selected_pages() {
        let fixture = open_fixture();
        let original = fixture.doc.clone();
        let first = page_text(&fixture, &original, 0);
        let last = page_text(&fixture, &original, 2);
        let sequence = std::sync::atomic::AtomicU64::new(1);
        let stem = std::env::temp_dir().join(format!("folio-write-{}", std::process::id()));
        let saved = stem.with_extension("pdf");
        let extracted = std::env::temp_dir().join(format!(
            "folio-extract-{}-{}.pdf",
            std::process::id(),
            sequence.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 0, 1],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        fixture.wait(|event| match event {
            Event::Edited { .. } => Some(()),
            _ => None,
        });
        fixture.engine.save(saved.clone());
        fixture.wait(|event| match event {
            Event::Saved { path, .. } => Some(path),
            _ => None,
        });
        fixture.engine.extract(extracted.clone(), vec![1, 0]);
        let count = fixture.wait(|event| match event {
            Event::Extracted { path, pages, .. } => {
                assert_eq!(path, extracted);
                Some(pages)
            }
            _ => None,
        });
        assert_eq!(count, 2);
        drop(fixture);

        let saved_doc = open_path(saved);
        assert_eq!(page_text(&saved_doc, &saved_doc.doc, 0), last);
        assert_eq!(page_text(&saved_doc, &saved_doc.doc, 1), first);
        drop(saved_doc);

        let extracted_doc = open_path(extracted);
        assert_eq!(extracted_doc.doc.pages.len(), 2);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 0), first);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 1), last);
    }

    #[test]
    fn edited_and_imported_pages_survive_search_extract_export_compact_and_both_saves() {
        let root = std::env::temp_dir().join(format!(
            "folio-content-chain-{}-{}",
            std::process::id(),
            std::sync::atomic::AtomicU64::new(1).fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let original_path = root.join("original.pdf");
        let import_path = root.join("import.pdf");
        std::fs::copy(fixture_path(), &original_path).unwrap();
        std::fs::copy(fixture_path(), &import_path).unwrap();
        let mut fixture = open_path(original_path.clone());
        let original = fixture.doc.clone();
        let texts: Vec<_> = (0..3)
            .map(|page| page_text(&fixture, &original, page))
            .collect();
        let same_lines = |left: &str, right: &str| {
            let mut left = left.lines().collect::<Vec<_>>();
            let mut right = right.lines().collect::<Vec<_>>();
            left.sort_unstable();
            right.sort_unstable();
            left == right
        };

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![2, 0],
            rotations: vec![(2, 1)],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| match event {
            Event::Edited { info, .. } => Some(info),
            _ => None,
        });
        fixture.engine.import_pages(ImportRequest {
            edit: EditRequest {
                doc: fixture.doc.id,
                sources: vec![2, 0],
                rotations: vec![(2, 1)],
                crops: Vec::new(),
            },
            source: ImportSource::Files(vec![import_path]),
            slot: 1,
        });
        let imported = fixture.wait(|event| match event {
            Event::Imported {
                info,
                first_source,
                count,
                slot,
                ..
            } => {
                assert_eq!((first_source, count, slot), (3, 3, 1));
                Some(info)
            }
            _ => None,
        });
        fixture.doc = imported;
        assert_eq!(fixture.doc.pages.len(), 5);

        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![4, 2, 0, 1],
            rotations: vec![(4, 1)],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| match event {
            Event::Edited { info, .. } => Some(info),
            _ => None,
        });
        assert_eq!(fixture.doc.pages.len(), 4);
        assert!(same_lines(&page_text(&fixture, &fixture.doc, 0), &texts[1]));
        assert_eq!(page_text(&fixture, &fixture.doc, 1), texts[2]);
        assert_eq!(page_text(&fixture, &fixture.doc, 2), texts[0]);
        assert_eq!(page_text(&fixture, &fixture.doc, 3), texts[1]);
        assert_eq!(search(&fixture, 91, "closing remarks", 0).len(), 1);

        let extracted = root.join("extracted.pdf");
        fixture.engine.extract(extracted.clone(), vec![1, 2]);
        fixture.wait(|event| match event {
            Event::Extracted { path, pages, .. } => {
                assert_eq!(path, extracted);
                assert_eq!(pages, 2);
                Some(())
            }
            _ => None,
        });
        let markdown = root.join("export.md");
        fixture.engine.export_markdown(markdown.clone());
        fixture.wait(|event| match event {
            Event::Exported { path, .. } => {
                assert_eq!(path, markdown);
                Some(())
            }
            _ => None,
        });
        let exported = std::fs::read_to_string(&markdown).unwrap();
        assert!(exported.contains("Sample Document"));
        assert!(exported.contains("closing remarks"));

        let compacted = root.join("compacted.pdf");
        fixture.engine.compact(compacted.clone());
        fixture.wait(|event| match event {
            Event::Compacted { path, .. } => {
                assert_eq!(path, compacted);
                Some(())
            }
            _ => None,
        });
        fixture.engine.save(original_path.clone());
        fixture.wait(|event| match event {
            Event::Saved { path, .. } => {
                assert_eq!(path, original_path);
                Some(())
            }
            _ => None,
        });
        let saved_as = root.join("saved-as.pdf");
        fixture.engine.save(saved_as.clone());
        fixture.wait(|event| match event {
            Event::Saved { path, .. } => {
                assert_eq!(path, saved_as);
                Some(())
            }
            _ => None,
        });
        drop(fixture);

        for path in [&original_path, &saved_as, &compacted] {
            let reopened = open_path(path.clone());
            assert_eq!(reopened.doc.pages.len(), 4);
            assert!(same_lines(
                &page_text(&reopened, &reopened.doc, 0),
                &texts[1]
            ));
            assert_eq!(page_text(&reopened, &reopened.doc, 1), texts[2]);
        }
        let extracted_doc = open_path(extracted);
        assert_eq!(extracted_doc.doc.pages.len(), 2);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 0), texts[2]);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 1), texts[0]);
        drop(extracted_doc);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_pdf_roundtrip_when_requested() {
        let Some(source) = std::env::var_os("FOLIO_REAL_PDF") else {
            return;
        };
        let source = PathBuf::from(source);
        let source_len = std::fs::metadata(&source).unwrap().len();
        let path = std::env::temp_dir().join(format!("folio-real-{}.pdf", std::process::id()));
        std::fs::copy(&source, &path).expect("copy real PDF for destructive testing");
        let fixture = open_path(path.clone());
        let original = fixture.doc.clone();
        assert!(original.pages.len() >= 3);
        let first = page_text(&fixture, &original, 0);
        let middle_page = original.pages.len() as u32 / 2;
        let middle = page_text(&fixture, &original, middle_page);
        let last_page = original.pages.len() as u32 - 1;
        let last_size = original.pages[last_page as usize];

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![last_page, 0, middle_page],
            rotations: vec![(last_page, 1)],
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info: doc, .. } => Some(doc),
            _ => None,
        });
        assert_eq!(edited.pages.len(), 3);
        assert!(
            (edited.pages[0].width - last_size.height).abs() < 2.0
                && (edited.pages[0].height - last_size.width).abs() < 2.0
        );
        assert_eq!(page_text(&fixture, &edited, 1), first);
        assert_eq!(page_text(&fixture, &edited, 2), middle);

        fixture.engine.save(path.clone());
        fixture.wait(|event| match event {
            Event::Saved { path: saved, .. } => Some(saved),
            _ => None,
        });
        drop(fixture);

        let reopened = open_path(path.clone());
        assert_eq!(reopened.doc.pages.len(), 3);
        assert_eq!(page_text(&reopened, &reopened.doc, 1), first);
        assert_eq!(page_text(&reopened, &reopened.doc, 2), middle);
        assert!(
            (reopened.doc.pages[0].width - last_size.height).abs() < 2.0
                && (reopened.doc.pages[0].height - last_size.width).abs() < 2.0
        );

        let extracted =
            std::env::temp_dir().join(format!("folio-real-extracted-{}.pdf", std::process::id()));
        reopened.engine.extract(extracted.clone(), vec![1, 2]);
        reopened.wait(|event| match event {
            Event::Extracted { path, pages, .. } => Some((path, pages)),
            _ => None,
        });
        drop(reopened);

        let extracted_doc = open_path(extracted);
        assert_eq!(extracted_doc.doc.pages.len(), 2);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 0), first);
        assert_eq!(page_text(&extracted_doc, &extracted_doc.doc, 1), middle);
        assert_eq!(std::fs::metadata(&source).unwrap().len(), source_len);
    }

    #[test]
    fn compacts_to_a_readable_pdf_copy() {
        let fixture = open_fixture();
        let path = std::env::temp_dir().join(format!("folio-compact-{}.pdf", std::process::id()));
        fixture.engine.compact(path.clone());
        let (before, after) = fixture.wait(|event| match event {
            Event::Compacted {
                path: saved,
                before,
                after,
                replaced,
                ..
            } => {
                assert_eq!(saved, path);
                assert!(replaced);
                Some((before, after))
            }
            _ => None,
        });
        assert!(before > 0);
        assert!(after > 0);
        drop(fixture);

        let compacted = open_path(path);
        assert_eq!(compacted.doc.pages.len(), 3);
    }

    #[test]
    fn bookmark_edit_save_rename_promote_add_and_reorder() {
        use lopdf::{Dictionary, Document, Object, Stream, dictionary};
        let root = std::env::temp_dir().join(format!("folio-bookmarks-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source.pdf");
        let dest = root.join("saved.pdf");
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let outline = doc.new_object_id();
        let mut pids = Vec::new();
        for width in [400, 500] {
            let contents = doc.add_object(Stream::new(Dictionary::new(), b"q Q".to_vec()));
            pids.push(doc.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),width.into(),300.into()],"Contents"=>contents,"Resources"=>Dictionary::new()}));
        }
        doc.objects.insert(pages,Object::Dictionary(dictionary!{"Type"=>"Pages","Count"=>2,"Kids"=>pids.iter().copied().map(Object::Reference).collect::<Vec<_>>() }));
        let parent = doc.new_object_id();
        let child = doc.new_object_id();
        let sibling = doc.new_object_id();
        let external = doc.new_object_id();
        let child_dest = vec![
            Object::Reference(pids[1]),
            Object::Name(b"XYZ".to_vec()),
            42.into(),
            123.into(),
            Object::Real(1.5),
        ];
        doc.objects.insert(parent,Object::Dictionary(dictionary!{"Title"=>lopdf::text_string("Parent"),"Parent"=>outline,"Dest"=>vec![Object::Reference(pids[0]),Object::Name(b"Fit".to_vec())],"First"=>child,"Last"=>child,"Count"=>1,"Next"=>sibling}));
        doc.objects.insert(child,Object::Dictionary(dictionary!{"Title"=>lopdf::text_string("Child"),"Parent"=>parent,"Dest"=>child_dest.clone(),"F"=>2}));
        doc.objects.insert(sibling,Object::Dictionary(dictionary!{"Title"=>lopdf::text_string("Sibling"),"Parent"=>outline,"Prev"=>parent,"Next"=>external,"Dest"=>vec![Object::Reference(pids[1]),Object::Name(b"Fit".to_vec())]}));
        let action = dictionary! {"S"=>"URI","URI"=>lopdf::text_string("https://example.org")};
        doc.objects.insert(external,Object::Dictionary(dictionary!{"Title"=>lopdf::text_string("External"),"Parent"=>outline,"Prev"=>sibling,"A"=>action.clone()}));
        doc.objects.insert(
            outline,
            Object::Dictionary(
                dictionary! {"Type"=>"Outlines","First"=>parent,"Last"=>external,"Count"=>4},
            ),
        );
        let catalog =
            doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,"Outlines"=>outline});
        doc.trailer.set("Root", catalog);
        doc.save(&source).unwrap();
        let original = std::fs::read(&source).unwrap();
        let fixture = open_path(source.clone());
        let id = |title: &str| {
            fixture
                .doc
                .outline
                .iter()
                .find(|n| n.title == title)
                .unwrap()
                .id
        };
        let request = fixture.engine.save_with_edits(
            dest.clone(),
            None,
            vec![
                BookmarkEdit::Rename {
                    id: id("Child"),
                    title: "子书签 𝑥²+𝛼₁ ∑∫".into(),
                },
                BookmarkEdit::Delete { id: id("Parent") },
                BookmarkEdit::Add {
                    id: 1 << 63,
                    title: "New".into(),
                    source_page: 0,
                },
            ],
            true,
        );
        let saved = fixture.wait(|event| match event {
            Event::Saved {
                request: actual,
                info,
                ..
            } if actual == request => Some(info),
            Event::JobFailed {
                request: actual,
                error,
                ..
            } if actual == request => panic!("{error}"),
            _ => None,
        });
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let rows = |info: &DocInfo| {
            info.outline
                .iter()
                .map(|n| (n.title.clone(), n.depth, n.page))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&saved),
            vec![
                ("子书签 𝑥²+𝛼₁ ∑∫".into(), 0, Some(1)),
                ("Sibling".into(), 0, Some(1)),
                ("New".into(), 0, Some(0))
            ]
        );
        let raw = Document::load(&dest).unwrap();
        assert_eq!(
            raw.get_dictionary(child).unwrap().get(b"Dest").unwrap(),
            &Object::Array(child_dest)
        );
        assert_eq!(
            raw.get_dictionary(child)
                .unwrap()
                .get(b"F")
                .unwrap()
                .as_i64()
                .unwrap(),
            2
        );
        assert_eq!(
            raw.get_dictionary(external).unwrap().get(b"A").unwrap(),
            &Object::Dictionary(action)
        );
        drop(fixture);
        let fixture = open_path(dest.clone());
        assert_eq!(rows(&fixture.doc), rows(&saved));
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![1, 0],
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { info, .. } => Some(info),
            Event::EditFailed { error, .. } => panic!("{error}"),
            _ => None,
        });
        assert_eq!(
            rows(&edited),
            vec![
                ("子书签 𝑥²+𝛼₁ ∑∫".into(), 0, Some(0)),
                ("Sibling".into(), 0, Some(0)),
                ("New".into(), 0, Some(1))
            ]
        );
        let path = root.join("reordered.pdf");
        let request = fixture.engine.save_with_edits(
            path.clone(),
            None,
            vec![BookmarkEdit::Add {
                id: (1 << 63) + 1,
                title: "Added after reorder".into(),
                source_page: 1,
            }],
            false,
        );
        let saved = fixture.wait(|event| match event {
            Event::Saved {
                request: actual,
                info,
                ..
            } if actual == request => Some(info),
            Event::JobFailed {
                request: actual,
                error,
                ..
            } if actual == request => panic!("{error}"),
            _ => None,
        });
        assert_eq!(
            saved
                .outline
                .iter()
                .find(|n| n.title == "Added after reorder")
                .unwrap()
                .page,
            Some(0)
        );
        drop(fixture);
        let reopened = open_path(path);
        assert_eq!(rows(&reopened.doc), rows(&saved));
        assert_eq!(reopened.doc.pages[0].width, 500.);
    }

    #[test]
    fn smart_prepare_publishes_same_bytes_and_protects_source() {
        let source =
            std::env::temp_dir().join(format!("folio-smart-input-{}.pdf", std::process::id()));
        // The shared sample fixture has a deliberately damaged startxref.
        // Build a strictly valid one here; malformed files are rejected.
        let mut doc = lopdf::Document::with_version("1.7");
        let pages = doc.new_object_id();
        let content = doc.add_object(lopdf::Stream::new(
            lopdf::Dictionary::new(),
            b"q Q".to_vec(),
        ));
        let page = doc.add_object(lopdf::dictionary! {
            "Type"=>"Page","Parent"=>pages,"Contents"=>content,
            "MediaBox"=>vec![0.into(),0.into(),400.into(),300.into()],
            "Resources"=>lopdf::Dictionary::new()
        });
        doc.objects.insert(pages,lopdf::Object::Dictionary(lopdf::dictionary!{"Type"=>"Pages","Kids"=>vec![lopdf::Object::Reference(page)],"Count"=>1}));
        let catalog = doc.add_object(lopdf::dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", catalog);
        doc.save(&source).unwrap();
        let fixture = open_path(source.clone());
        let original = std::fs::read(&source).unwrap();
        let cancel_request = fixture.engine.smart_prepare(
            smart_compression::Preset::Balanced,
            true,
            Default::default(),
            Arc::new(AtomicBool::new(true)),
        );
        loop {
            match fixture
                .events
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
            {
                Event::JobFailed { request, .. } if request == cancel_request => break,
                Event::SmartPrepared { request, .. } if request == cancel_request => {
                    panic!("cancelled preview published")
                }
                _ => {}
            }
        }
        let request = fixture.engine.smart_prepare(
            smart_compression::Preset::Balanced,
            true,
            Default::default(),
            Arc::new(AtomicBool::new(false)),
        );
        let prepared = fixture.wait(|event| match event {
            Event::SmartPrepared {
                doc,
                request: actual,
                prepared,
            } if actual == request => {
                assert_eq!(doc, fixture.doc.id);
                Some(prepared)
            }
            _ => None,
        });
        let out =
            std::env::temp_dir().join(format!("folio-smart-prepared-{}.pdf", std::process::id()));
        fixture.engine.publish_smart(out.clone(), prepared.clone());
        fixture.wait(|event| match event {
            Event::Compacted { path, .. } if path == out => Some(()),
            _ => None,
        });
        assert_eq!(std::fs::read(&out).unwrap(), prepared.bytes);
        let request = fixture.engine.publish_smart(source.clone(), prepared);
        loop {
            match fixture
                .events
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
            {
                Event::JobFailed {
                    request: actual, ..
                } if actual == request => break,
                Event::Compacted {
                    request: actual, ..
                } if actual == request => panic!("source overwritten"),
                _ => {}
            }
        }
        assert_eq!(std::fs::read(&source).unwrap(), original);
        drop(fixture);
        let _ = std::fs::remove_file(source);
        let _ = std::fs::remove_file(out);
    }

    /// Optional real-file acceptance run, using the same worker job as the dialog.
    /// Source and destination are supplied externally and never committed.
    #[test]
    #[ignore = "requires a caller-supplied source PDF and a temporary output path"]
    fn lossless_predictor_real_document() {
        let source = PathBuf::from(std::env::var_os("FOLIO_SMART_INPUT").expect("source PDF"));
        let dest = PathBuf::from(std::env::var_os("FOLIO_SMART_OUTPUT").expect("output PDF"));
        let original = std::fs::metadata(&source).unwrap().len();
        let fixture = open_path(source);
        let pages = fixture.doc.pages.clone();
        let outline = fixture.doc.outline.clone();
        let start = std::time::Instant::now();
        let request = fixture.engine.compact(dest.clone());
        loop {
            match fixture
                .events
                .recv_timeout(Duration::from_secs(180))
                .expect("lossless compress completes")
            {
                Event::Compacted {
                    request: actual,
                    path,
                    before,
                    after,
                    ..
                } if actual == request => {
                    assert_eq!(path, dest);
                    assert_eq!(before, original);
                    assert_eq!(std::fs::metadata(&dest).unwrap().len(), after);
                    eprintln!(
                        "Lossless: {before} -> {after} bytes in {:.2}s",
                        start.elapsed().as_secs_f32()
                    );
                    break;
                }
                Event::Progress {
                    request: actual,
                    done,
                    total,
                    ..
                } if actual == request && (done % 50 == 0 || done == total) => {
                    eprintln!("{done}/{total} in {:.2}s", start.elapsed().as_secs_f32())
                }
                Event::JobFailed {
                    request: actual,
                    error,
                    ..
                } if actual == request => panic!("{error}"),
                _ => {}
            }
        }
        drop(fixture);
        let reopened = open_path(dest);
        assert_eq!(reopened.doc.pages, pages);
        assert_eq!(reopened.doc.outline.len(), outline.len());
        for (item, original) in reopened.doc.outline.iter().zip(outline) {
            assert_eq!(
                (&item.title, item.depth, item.page),
                (&original.title, original.depth, original.page)
            );
        }
    }

    #[test]
    #[ignore = "requires a caller-supplied source PDF and a temporary output path"]
    fn smart_compression_real_document() {
        let source = PathBuf::from(std::env::var_os("FOLIO_SMART_INPUT").expect("source PDF"));
        let dest = PathBuf::from(std::env::var_os("FOLIO_SMART_OUTPUT").expect("output PDF"));
        let preset = match std::env::var("FOLIO_SMART_PRESET").as_deref() {
            Ok("high") => smart_compression::Preset::High,
            Ok("small") => smart_compression::Preset::Small,
            _ => smart_compression::Preset::Balanced,
        };
        let fixture = open_path(source);
        let pages = fixture.doc.pages.clone();
        let outline = fixture.doc.outline.clone();
        let start = std::time::Instant::now();
        let request = fixture.engine.smart_prepare(
            preset,
            true,
            Default::default(),
            Arc::new(AtomicBool::new(false)),
        );
        let prepared = loop {
            match fixture
                .events
                .recv_timeout(Duration::from_secs(180))
                .expect("pre-export completes")
            {
                Event::SmartPrepared {
                    request: actual,
                    prepared,
                    ..
                } if actual == request => break prepared,
                Event::Progress {
                    request: actual,
                    done,
                    total,
                    ..
                } if actual == request && (done % 20 == 0 || done == total) => {
                    eprintln!("{done}/{total} in {:.2}s", start.elapsed().as_secs_f32())
                }
                Event::JobFailed {
                    request: actual,
                    error,
                    ..
                } if actual == request => panic!("{error}"),
                _ => {}
            }
        };
        eprintln!(
            "Prepared: {} -> {} bytes in {:.2}s",
            prepared.before,
            prepared.bytes.len(),
            start.elapsed().as_secs_f32()
        );
        let publish = std::time::Instant::now();
        let request = fixture.engine.publish_smart(dest.clone(), prepared.clone());
        fixture.wait(|event| match event {
            Event::Compacted {
                request: actual,
                path,
                after,
                ..
            } if actual == request => {
                assert_eq!(path, dest);
                assert_eq!(after, prepared.bytes.len() as u64);
                Some(())
            }
            _ => None,
        });
        assert_eq!(std::fs::read(&dest).unwrap(), prepared.bytes);
        eprintln!(
            "Publish verified byte-identical in {:.3}s",
            publish.elapsed().as_secs_f32()
        );
        drop(fixture);
        let reopened = open_path(dest);
        assert_eq!(reopened.doc.pages, pages);
        assert_eq!(reopened.doc.outline.len(), outline.len());
        for (item, original) in reopened.doc.outline.iter().zip(outline) {
            assert_eq!(
                (&item.title, item.depth, item.page),
                (&original.title, original.depth, original.page)
            );
        }
    }

    #[test]
    fn renders_tiles_at_the_requested_scale() {
        let fixture = open_fixture();
        let scale = 2.0f32;

        // At 2 px/pt a letter page is 1224 x 1584: the last column is a
        // partial tile.
        let corner = TileKey {
            page: 0,
            scale: scale.to_bits(),
            col: 2,
            row: 0,
        };
        let title = TileKey { col: 0, ..corner };

        fixture.want(Wanted {
            tiles: vec![title, corner],
            ..Wanted::default()
        });

        let mut seen = Vec::new();

        while seen.len() < 2 {
            let (key, bitmap) = fixture.wait(|event| match event {
                Event::Tile { key, bitmap, .. } => Some((key, bitmap)),
                _ => None,
            });

            assert_eq!(bitmap.rgba.len() as u32, bitmap.width * bitmap.height * 4);

            if key == title {
                assert_eq!((bitmap.width, bitmap.height), (TILE, TILE));
                // The heading puts ink on this tile, on white paper.
                assert!(bitmap.rgba.chunks(4).any(|pixel| pixel[0] < 64));
                assert_eq!(&bitmap.rgba[..4], [255, 255, 255, 255]);
            } else {
                assert_eq!((bitmap.width, bitmap.height), (1224 - 2 * TILE, TILE));
            }

            seen.push(key);
        }
    }

    #[test]
    fn renders_a_tile_again_only_once_it_is_known_to_have_arrived() {
        let fixture = open_fixture();
        let key = TileKey {
            page: 0,
            scale: 1.0f32.to_bits(),
            col: 0,
            row: 0,
        };
        // Whether asking for the tile, of a UI that has taken in `received`
        // of them, has it rendered. The text is asked for along with it
        // because it always answers, and after any tile.
        let ask = |received| {
            let mut rendered = false;

            fixture.want(Wanted {
                received,
                tiles: vec![key],
                texts: vec![0],
                ..Wanted::default()
            });

            fixture.wait(|event| match event {
                Event::Tile { .. } => {
                    rendered = true;
                    None
                }
                Event::Text { .. } => Some(()),
                _ => None,
            });

            rendered
        };

        assert!(ask(0), "rendered the first time");

        // Asked for by a UI that has not seen it yet: it is on its way.
        assert!(!ask(0), "not rendered while in flight");

        // The UI has had it, and wants it still: it let go of it.
        assert!(ask(1), "rendered again once dropped");
        assert!(!ask(1), "and is on its way again");
    }

    #[test]
    fn renders_evicted_tile_again_after_edit_resets_tile_counter() {
        let mut fixture = open_fixture();
        let original = fixture.doc.clone();
        let scale = 1.0f32.to_bits();

        // Render several tiles before editing so `tiles_sent` advances past 1.
        for page in 0..3 {
            let key = TileKey {
                page,
                scale,
                col: 0,
                row: 0,
            };
            fixture.want(Wanted {
                received: page as u64,
                tiles: vec![key],
                ..Wanted::default()
            });
            fixture.wait(|event| match event {
                Event::Tile { doc, key: got, .. } if doc == original.id && got == key => Some(()),
                _ => None,
            });
        }

        fixture.engine.apply_edit(EditRequest {
            doc: original.id,
            sources: vec![0, 1, 2],
            rotations: vec![(0, 1)],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| match event {
            Event::Edited { info, .. } => Some(info),
            _ => None,
        });

        let key = TileKey {
            page: 0,
            scale,
            col: 0,
            row: 0,
        };
        let ask = |received| {
            let mut rendered = false;
            fixture.want(Wanted {
                received,
                tiles: vec![key],
                texts: vec![0],
                ..Wanted::default()
            });
            fixture.wait(|event| match event {
                Event::Tile { doc, .. } if doc == fixture.doc.id => {
                    rendered = true;
                    None
                }
                Event::Text { doc, .. } if doc == fixture.doc.id => Some(()),
                _ => None,
            });
            rendered
        };

        // After edit, the UI resets `received` to 0; after receiving tile #1,
        // asking again with `received = 1` must re-render it instead of
        // thinking it is still in flight against the pre-edit `tiles_sent`.
        assert!(ask(0), "rendered first time after edit");
        assert!(!ask(0), "deduplicated while in flight");
        assert!(ask(1), "re-rendered once acknowledged and evicted");
    }

    #[test]
    fn renders_thumbnails() {
        let fixture = open_fixture();

        fixture.want(Wanted {
            thumbnails: vec![1],
            ..Wanted::default()
        });

        let (page, bitmap) = fixture.wait(|event| match event {
            Event::Thumbnail { page, bitmap, .. } => Some((page, bitmap)),
            _ => None,
        });

        assert_eq!(page, 1);
        assert_eq!(bitmap.width, THUMBNAIL_WIDTH);
        assert_eq!(
            bitmap.height,
            (792.0 * THUMBNAIL_WIDTH as f32 / 612.0).round() as u32
        );
    }

    #[test]
    fn starts_on_the_plan_before_being_asked() {
        let (sender, events) = mpsc::channel();
        let engine = Engine::spawn(move |event| {
            let _ = sender.send(event);
        });

        engine.open(
            fixture_path(),
            Some(Box::new(|doc| {
                assert_eq!(doc.pages.len(), 3);

                Wanted {
                    thumbnails: vec![2],
                    ..Wanted::default()
                }
            })),
        );

        let mut opened = false;

        // Nothing else is asked of the engine, and the thumbnail still comes.
        loop {
            match events.recv_timeout(Duration::from_secs(20)) {
                Ok(Event::Opened { .. }) => opened = true,
                Ok(Event::Thumbnail { page, .. }) => {
                    assert_eq!(page, 2);
                    break;
                }
                other => panic!("expected the planned thumbnail, got {other:?}"),
            }
        }

        assert!(opened);
    }

    #[test]
    fn ignores_what_was_wanted_of_another_document() {
        let fixture = open_fixture();

        fixture.engine.want(
            fixture.doc.id + 1,
            Wanted {
                thumbnails: vec![0],
                ..Wanted::default()
            },
        );
        fixture.want(Wanted {
            texts: vec![1],
            ..Wanted::default()
        });

        // Had the first request been served, its thumbnail would come first.
        match fixture.events.recv_timeout(Duration::from_secs(20)) {
            Ok(Event::Text { page: 1, .. }) => {}
            other => panic!("expected the text of page 2, got {other:?}"),
        }
    }

    #[test]
    fn extracts_text_in_view_space() {
        let fixture = open_fixture();

        fixture.want(Wanted {
            texts: vec![0],
            ..Wanted::default()
        });

        let text = fixture.wait(|event| match event {
            Event::Text { page: 0, text, .. } => Some(text),
            _ => None,
        });

        let first = &text.lines[0];

        assert_eq!(text.text(first.glyphs.clone()).trim(), "Sample Document");
        // The title's baseline is 72pt from the top of a 792pt page, so in
        // view space (origin top-left) the line sits just above y = 72.
        assert!(
            first.rect.y0 > 40.0 && first.rect.y1 < 85.0,
            "{:?}",
            first.rect
        );
        assert!((first.rect.x0 - 72.0).abs() < 3.0, "{:?}", first.rect);
    }

    #[test]
    fn reads_the_links_of_a_page() {
        let fixture = open_fixture();

        fixture.want(Wanted {
            texts: vec![0],
            ..Wanted::default()
        });

        let text = fixture.wait(|event| match event {
            Event::Text { page: 0, text, .. } => Some(text),
            _ => None,
        });

        // One to an address, one to a place on the second page, one to the
        // third page. Neither the annotation that is not a link nor the link
        // that would run a program is among them.
        let targets: Vec<_> = text.links.iter().map(|link| link.target.clone()).collect();

        assert_eq!(
            targets,
            [
                Target::Uri("https://example.com/folio?q=1".into()),
                Target::Page {
                    page: 1,
                    top: Some(52.0)
                },
                Target::Page { page: 2, top: None },
            ]
        );

        // In view space, like the text: 653 to 667pt up a 792pt page.
        assert_eq!(
            text.links[0].rect,
            Rect {
                x0: 72.0,
                y0: 125.0,
                x1: 200.0,
                y1: 139.0
            }
        );
        assert_eq!(text.link_at(100.0, 130.0), Some(&text.links[0]));
        assert_eq!(text.link_at(100.0, 150.0), None);
    }

    #[test]
    fn reads_the_addresses_a_page_writes_out() {
        let fixture = open_fixture();

        fixture.want(Wanted {
            texts: vec![1],
            ..Wanted::default()
        });

        let text = fixture.wait(|event| match event {
            Event::Text { page: 1, text, .. } => Some(text),
            _ => None,
        });

        let targets: Vec<_> = text.links.iter().map(|link| link.target.clone()).collect();

        // The address in the text, whole, in place of the link to its first
        // part that is marked over it; and a marked address with letters
        // outside ASCII, written a byte to the letter.
        assert_eq!(
            targets,
            [
                Target::Uri("https://example.com/docs".into()),
                Target::Uri("http://example.com/b\u{fa}squeda#caf\u{e9}".into())
            ]
        );

        // Under the address and not the words before it, nor the full stop.
        let rect = text.links[0].rect;
        let line = text
            .lines
            .iter()
            .find(|line| text.text(line.glyphs.clone()).contains("described"))
            .expect("line exists");

        assert!(rect.x0 > line.rect.x0 + 60.0, "{rect:?} in {:?}", line.rect);
        assert!(rect.x1 < line.rect.x1 - 1.0, "{rect:?} in {:?}", line.rect);
        assert!((rect.y0 - line.rect.y0).abs() < 0.01, "{rect:?}");
    }

    #[test]
    fn copies_a_selection_across_pages() {
        let fixture = open_fixture();

        fixture.want(Wanted {
            texts: vec![0],
            ..Wanted::default()
        });

        let text = fixture.wait(|event| match event {
            Event::Text { page: 0, text, .. } => Some(text),
            _ => None,
        });

        // From the start of the "second paragraph" line to the end of the
        // document.
        let line = text
            .lines
            .iter()
            .find(|line| {
                text.text(line.glyphs.clone())
                    .starts_with("The second paragraph")
            })
            .expect("line exists");

        fixture.engine.copy(
            Anchor {
                page: 0,
                x: line.rect.x0 - 1.0,
                y: line.rect.center_y(),
            },
            Anchor::end_of(1),
            Granularity::Char,
        );

        let copied = fixture.wait(|event| match event {
            Event::Copied(text) => Some(text),
            _ => None,
        });

        assert!(
            copied.starts_with("The second paragraph is separated"),
            "{copied:?}"
        );
        assert!(copied.contains("first item"), "{copied:?}");
        assert!(
            copied.contains("closing remarks of the document."),
            "{copied:?}"
        );
        assert!(
            copied.ends_with("described at https://example.com/docs."),
            "{copied:?}"
        );
        assert!(!copied.contains("Introduction"), "{copied:?}");
    }

    /// Runs a search to its end, returning the matches in arrival order.
    fn search(fixture: &Fixture, id: u64, query: &str, from: u32) -> Vec<Match> {
        let mut found = Vec::new();

        fixture.engine.search(id, query.into(), from);

        fixture.wait(|event| match event {
            Event::Matches {
                search, matches, ..
            } if search == id => {
                found.extend(matches);
                None
            }
            Event::SearchDone { search, capped, .. } if search == id => {
                assert!(!capped);
                Some(())
            }
            _ => None,
        });

        found
    }

    #[test]
    fn searches_the_document() {
        let fixture = open_fixture();

        // Twice on the first page, in any case, with a highlight each.
        let found = search(&fixture, 1, "PARAGRAPH", 0);

        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().all(|found| found.page == 0));
        assert!(found[0].start < found[1].start);

        for found in &found {
            let [rect] = found.rects[..] else {
                panic!("one line each: {found:?}");
            };

            assert!(rect.x0 >= 70.0 && rect.x1 <= 545.0, "{rect:?}");
            assert!(rect.width() > 30.0 && rect.height() > 6.0, "{rect:?}");
        }

        // A word the fixture breaks across two lines with a hyphen.
        let found = search(&fixture, 2, "hyphenated", 0);

        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rects.len(), 2, "{found:?}");

        // Pages are searched from the one asked for, wrapping round.
        let pages: Vec<u32> = search(&fixture, 3, "the", 1)
            .iter()
            .map(|found| found.page)
            .collect();
        let first_page = pages.iter().position(|page| *page == 0).expect("on page 1");

        assert_eq!(pages[0], 1, "{pages:?}");
        assert!(
            pages[first_page..].iter().all(|page| *page == 0),
            "{pages:?}"
        );

        assert!(search(&fixture, 4, "no such words", 0).is_empty());
    }

    #[test]
    fn a_new_search_replaces_the_one_running() {
        let fixture = open_fixture();

        fixture.engine.search(1, "the".into(), 0);
        fixture.engine.search(2, "   ".into(), 0);

        let found = search(&fixture, 3, "closing remarks", 0);

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].page, 1);
    }

    #[test]
    fn searching_for_nothing_searchable_still_completes() {
        let fixture = open_fixture();

        // A lone combining mark passes the find bar's non-empty check but
        // folds to nothing; the search must still finish.
        let found = search(&fixture, 9, "\u{301}", 0);

        assert!(found.is_empty());
    }

    #[test]
    fn carries_on_across_a_change_of_handle() {
        let fixture = open_fixture();

        let first_line = |fixture: &Fixture| {
            fixture.want(Wanted {
                texts: vec![0],
                ..Wanted::default()
            });

            let text = fixture.wait(|event| match event {
                Event::Text { page: 0, text, .. } => Some(text),
                _ => None,
            });

            text.text(text.lines[0].glyphs.clone())
        };

        let before = first_line(&fixture);

        // Thumbnails parse their page afresh each time, so enough of them
        // has the engine trade its handle on the document for a new one.
        for round in 0..150 {
            fixture.want(Wanted {
                thumbnails: vec![1 + round % 2],
                ..Wanted::default()
            });

            fixture.wait(|event| match event {
                Event::Thumbnail { .. } => Some(()),
                _ => None,
            });
        }

        assert_eq!(first_line(&fixture), before);
        assert_eq!(search(&fixture, 9, "closing remarks", 0).len(), 1);
    }

    #[test]
    fn exports_markdown() {
        let fixture = open_fixture();
        let dest = std::env::temp_dir().join(format!("folio-export-{}.md", std::process::id()));

        fixture.engine.export_markdown(dest.clone());

        let written = fixture.wait(|event| match event {
            Event::Exported { path, .. } => Some(path),
            _ => None,
        });

        let markdown = std::fs::read_to_string(&written).expect("export exists");
        let _ = std::fs::remove_file(&written);

        assert_eq!(
            markdown,
            "# Sample Document\n\n\
             ## Introduction\n\n\
             This fixture exercises the text layer of the reader. It has enough body text \
             for the exporter to find the body size, a hyphenated word, and a second \
             paragraph below.\n\n\
             The second paragraph is separated by vertical space.\n\n\
             - first item\n- second item\n\n\
             ```\nlet answer = 42;\n```\n\n\
             ## Results\n\n\
             The second page holds the closing remarks of the document.\n\n\
             It is described at https://example.com/docs.\n\n\
             Table 1: Scores by model.\n\n\
             | Model | Score | Cost |\n\
             | --- | --- | --- |\n\
             | Small | 27.3 | 3.3 |\n\
             | Big net | 28.4 | 2.3 |\n\n\
             | Option | Description |\n\
             | --- | --- |\n\
             | `-p` | Show the patch introduced with each commit. |\n\
             | `--stat` | Show statistics. |\n"
        );
    }

    #[test]
    fn exports_selected_pages_to_markdown_and_images_preserving_page_numbers() {
        let fixture = open_fixture();
        let dir = std::env::temp_dir().join(format!(
            "folio-selected-export-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Markdown export of only page 2 (0-based index 1) omits page 1 and preserves heading.
        let md_dest = dir.join("page2.md");
        let request = fixture
            .engine
            .export_markdown_pages(md_dest.clone(), Some(vec![1]));
        let mut totals = Vec::new();
        let written = fixture.wait(|event| match event {
            Event::Progress {
                request: got,
                total,
                ..
            } if got == request => {
                totals.push(total);
                None
            }
            Event::Exported {
                request: got, path, ..
            } if got == request => Some(path),
            _ => None,
        });
        assert_eq!(totals, vec![1]);
        let markdown = std::fs::read_to_string(&written).unwrap();
        assert!(markdown.contains("Results"));
        assert!(markdown.contains("closing remarks"));
        assert!(!markdown.contains("Introduction"));

        // 2. PNG export of pages [0, 2] exports only those two pages with their original page numbers,
        // and re-exporting into the same directory overwrites same-named images cleanly.
        let stem = fixture
            .doc
            .path
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let img_dest = dir.join(raster::export_folder_name(&stem, raster::Format::Png));
        let settings = raster::Settings {
            format: raster::Format::Png,
            dpi: 72.0,
            quality: 75,
        };
        for _ in 0..2 {
            let request =
                fixture
                    .engine
                    .export_raster_pages(img_dest.clone(), settings, Some(vec![0, 2]));
            let mut raster_totals = Vec::new();
            let exported_dir = fixture.wait(|event| match event {
                Event::Progress {
                    request: got,
                    total,
                    ..
                } if got == request => {
                    raster_totals.push(total);
                    None
                }
                Event::Exported {
                    request: got, path, ..
                } if got == request => Some(path),
                _ => None,
            });
            assert_eq!(raster_totals, vec![2, 2]);
            let mut files: Vec<String> = std::fs::read_dir(&exported_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            files.sort();
            assert_eq!(
                files,
                vec![format!("01_{stem}.png"), format!("03_{stem}.png")]
            );
        }

        // 3. Invalid page selection fails cleanly without creating output.
        let bad_dest = dir.join("invalid.md");
        let bad_req = fixture
            .engine
            .export_markdown_pages(bad_dest.clone(), Some(vec![99]));
        let failed = loop {
            match fixture
                .events
                .recv_timeout(Duration::from_secs(20))
                .expect("engine answered in time")
            {
                Event::JobFailed {
                    request: got, kind, ..
                } if got == bad_req => break kind,
                Event::Exported { request: got, .. } if got == bad_req => {
                    panic!("invalid export unexpectedly succeeded")
                }
                _ => {}
            }
        };
        assert_eq!(failed, JobKind::Export);
        assert!(!bad_dest.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_export_rejects_its_source_and_canonical_alias() {
        let path = disposable_fixture();
        let fixture = open_path(path.clone());
        let original = std::fs::read(&path).expect("read source");
        let alias_dir = path.with_extension("alias-dir");
        std::fs::create_dir_all(&alias_dir).expect("create alias directory");
        let alias = alias_dir.join("..").join(path.file_name().unwrap());

        for dest in [path.clone(), alias] {
            let request = fixture.engine.export_markdown(dest);
            loop {
                match fixture
                    .events
                    .recv_timeout(Duration::from_secs(20))
                    .expect("engine answered in time")
                {
                    Event::JobFailed {
                        request: failed,
                        kind,
                        ..
                    } => {
                        assert_eq!(failed, request);
                        assert_eq!(kind, JobKind::Export);
                        break;
                    }
                    Event::Progress {
                        request: started, ..
                    }
                    | Event::Exported {
                        request: started, ..
                    } => {
                        panic!("source export started: {started}");
                    }
                    _ => {}
                }
            }
            assert_eq!(
                std::fs::read(&path).expect("source remains readable"),
                original
            );
        }

        drop(fixture);
        std::fs::remove_dir_all(alias_dir).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn engines_share_the_library_without_harm() {
        // Each on a thread of its own, with nothing to keep them apart but
        // the engines themselves: a document read while another is being
        // parsed or drawn comes back whole.
        let readers: Vec<_> = (0..16)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..4 {
                        let fixture = open_fixture();

                        assert_eq!(fixture.doc.pages.len(), 3);
                        assert_eq!(fixture.doc.outline.len(), 2);

                        fixture.want(Wanted {
                            tiles: vec![TileKey {
                                page: 0,
                                scale: 2.0f32.to_bits(),
                                col: 0,
                                row: 0,
                            }],
                            texts: vec![0, 1, 2],
                            ..Wanted::default()
                        });

                        let glyphs: usize = (0..3)
                            .map(|_| {
                                fixture.wait(|event| match event {
                                    Event::Text { text, .. } => Some(text.glyphs.len()),
                                    _ => None,
                                })
                            })
                            .sum();

                        assert!(glyphs > 500, "{glyphs} glyphs");
                    }
                })
            })
            .collect();

        for reader in readers {
            reader.join().expect("the document was read whole");
        }
    }

    #[test]
    fn raster_exports_preserve_edited_geometry_and_remove_pdf_text() {
        use raster::{Format, Settings};
        let mut fixture = open_fixture();
        let mut sources: Vec<_> = (0..fixture.doc.pages.len() as u32).collect();
        sources.reverse();
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: sources.clone(),
            rotations: vec![(sources[0], 1)],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Edited { info, .. } = event {
                Some(info)
            } else {
                None
            }
        });
        let root = std::env::temp_dir().join(format!("folio-raster-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for format in [Format::Png, Format::Jpg, Format::Pdf] {
            let settings = Settings {
                format,
                dpi: 108.0,
                quality: 75,
            };
            let dest = root.join(format!("{format:?}"));
            fixture.engine.export_raster(dest.clone(), settings);
            let exported = fixture.wait(|event| {
                if let Event::Exported { path, .. } = event {
                    Some(path)
                } else {
                    None
                }
            });
            assert_eq!(exported, dest);
            if format == Format::Pdf {
                let copy = open_path(dest.clone());
                assert_eq!(copy.doc.pages, fixture.doc.pages);
                assert!(copy.doc.outline.is_empty());
                for page in 0..copy.doc.pages.len() as u32 {
                    assert!(page_text(&copy, &copy.doc, page).trim().is_empty());
                }
                drop(copy);
                std::fs::remove_file(&dest).unwrap();
            } else {
                assert_eq!(
                    std::fs::read_dir(&dest).unwrap().count(),
                    fixture.doc.pages.len()
                );
                let stem = fixture
                    .doc
                    .path
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let total_pages = fixture.doc.pages.len() as u32;
                for (index, size) in fixture.doc.pages.iter().enumerate() {
                    let path = dest.join(raster::page_filename(
                        &stem,
                        index as u32,
                        total_pages,
                        format,
                    ));
                    let decoded = image::open(&path).unwrap();
                    assert_eq!(
                        (decoded.width(), decoded.height()),
                        settings.dimensions(*size).unwrap()
                    );
                    assert!(
                        decoded
                            .into_rgb8()
                            .pixels()
                            .any(|pixel| pixel.0.iter().any(|channel| *channel < 180))
                    );
                    std::fs::remove_file(path).unwrap();
                }
                std::fs::remove_dir(dest).unwrap();
            }
        }
        let settings = Settings {
            format: Format::Pdf,
            dpi: 144.0,
            quality: 75,
        };
        fixture.engine.estimate_raster(42, settings);
        let (request, bytes) = fixture.wait(|event| {
            if let Event::RasterEstimated { request, bytes, .. } = event {
                Some((request, bytes))
            } else {
                None
            }
        });
        assert_eq!(request, 42);
        assert!(bytes.unwrap() > 4096);
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn estimating_a_document_without_pages_fails_instead_of_dying() {
        let pdfium = super::worker::pdfium().as_ref().expect("pdfium for test");
        let empty = pdfium.create_new_pdf().expect("create empty pdf");
        let path =
            std::env::temp_dir().join(format!("folio-zero-pages-{}.pdf", std::process::id()));
        std::fs::write(&path, empty.save_to_bytes().expect("serialize empty pdf")).unwrap();

        let fixture = open_path(path.clone());
        assert!(fixture.doc.pages.is_empty());

        // Used to index pages[0] of an empty list and kill the worker,
        // leaving the request unanswered forever.
        fixture.engine.estimate_raster(
            11,
            raster::Settings {
                format: raster::Format::Pdf,
                dpi: 144.0,
                quality: 75,
            },
        );
        let (request, bytes) = fixture.wait(|event| {
            if let Event::RasterEstimated { request, bytes, .. } = event {
                Some((request, bytes))
            } else {
                None
            }
        });
        assert_eq!(request, 11);
        assert!(bytes.is_err(), "{bytes:?}");

        drop(fixture);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn failed_replace_keeps_unsaved_edits_for_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = disposable_fixture();
        let mut fixture = open_path(path.clone());
        let expected = page_text(&fixture, &fixture.doc, 2);
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![2, 1, 0],
            rotations: vec![],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Edited { info, .. } = event {
                Some(info)
            } else {
                None
            }
        });
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        fixture.engine.save(path.clone());
        loop {
            let event = fixture
                .events
                .recv_timeout(Duration::from_secs(20))
                .unwrap();
            if let Event::JobFailed { kind, .. } = event {
                assert_eq!(kind, JobKind::Save);
                break;
            }
        }
        assert_eq!(page_text(&fixture, &fixture.doc, 0), expected);
        drop(lock);
        fixture.engine.save(path.clone());
        fixture.wait(|event| {
            if let Event::Saved { path, .. } = event {
                Some(path)
            } else {
                None
            }
        });
        drop(fixture);
        let reopened = open_path(path.clone());
        assert_eq!(page_text(&reopened, &reopened.doc, 0), expected);
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn png_alpha_and_odd_width_survive_pdf_roundtrip() {
        let path = std::env::temp_dir().join(format!("folio-alpha-{}.png", std::process::id()));
        let pdf = path.with_extension("pdf");
        image::RgbaImage::from_fn(63, 20, |x, _| {
            let alpha = match x {
                0..=20 => 0,
                21..=41 => 128,
                _ => 255,
            };
            image::Rgba([255, 0, 0, alpha])
        })
        .save(&path)
        .unwrap();
        let fixture = open_path(path.clone());
        std::fs::remove_file(path).unwrap();
        let bitmap = image_tile(&fixture, 1.0, 0, 0);
        assert_eq!((bitmap.width, bitmap.height), (63, 20));
        for (x, expected) in [(10, 255), (30, 127), (50, 0)] {
            let i = (10 * 63 + x) * 4;
            assert_eq!(&bitmap.rgba[i..i + 4], &[255, expected, expected, 255]);
        }
        fixture.engine.save(pdf.clone());
        fixture.wait(|event| matches!(event, Event::Saved { .. }).then_some(()));
        drop(fixture);
        let saved = open_path(pdf.clone());
        assert_eq!(image_tile(&saved, 1.0, 0, 0).rgba, bitmap.rgba);
        drop(saved);
        std::fs::remove_file(pdf).unwrap();
    }

    #[test]
    fn ordinary_jpeg_is_embedded_and_exif_rotation_still_applies() {
        let image = image::RgbImage::from_fn(80, 40, |x, _| {
            if x < 40 {
                image::Rgb([230, 20, 30])
            } else {
                image::Rgb([10, 50, 220])
            }
        });
        let mut bytes = raster::jpeg(&image, 95).unwrap();
        let path = std::env::temp_dir().join(format!("folio-direct-{}.jpg", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let fixture = open_path(path.clone());
        let saved = path.with_extension("pdf");
        fixture.engine.save(saved.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        let pdf = std::fs::read(&saved).unwrap();
        assert!(pdf.windows(bytes.len()).any(|window| window == bytes));
        std::fs::remove_file(saved).unwrap();
        drop(fixture);

        // EXIF little-endian IFD with a single Orientation=6 (90° clockwise).
        let exif = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        bytes.splice(2..2, exif.iter().copied());
        std::fs::write(&path, bytes).unwrap();
        let rotated = open_path(path.clone());
        std::fs::remove_file(path).unwrap();
        let bitmap = image_tile(&rotated, 1.0, 0, 0);
        assert_eq!((bitmap.width, bitmap.height), (40, 80));
        assert!(bitmap.rgba[0] > 200);
        assert!(bitmap.rgba[bitmap.rgba.len() - 2] > 200);
    }

    #[test]
    fn tiled_scroll_png_roundtrips_as_one_page_in_both_directions() {
        for (w, h) in [(17003, 32), (32, 17003)] {
            let path =
                std::env::temp_dir().join(format!("folio-scroll-{}-{w}.png", std::process::id()));
            let pdf = path.with_extension("pdf");
            image::RgbaImage::from_fn(w, h, |x, y| {
                if x + y < 4096 {
                    image::Rgba([255, 0, 0, 128])
                } else {
                    image::Rgba([0, 0, 255, 255])
                }
            })
            .save(&path)
            .unwrap();
            let fixture = open_path(path.clone());
            std::fs::remove_file(path).unwrap();
            assert_eq!(fixture.doc.pages.len(), 1);
            let first = image_tile(&fixture, 1., 0, 0);
            assert_eq!(&first.rgba[..4], &[255, 127, 127, 255]);
            fixture.engine.save(pdf.clone());
            fixture.wait(|event| matches!(event, Event::Saved { .. }).then_some(()));
            drop(fixture);
            let saved = open_path(pdf.clone());
            assert_eq!(saved.doc.pages.len(), 1);
            assert_eq!(image_tile(&saved, 1., 0, 0).rgba, first.rgba);
            for index in [8, 33] {
                let (col, row) = if w > h { (index, 0) } else { (0, index) };
                let tile = image_tile(&saved, 1., col, row);
                for (i, p) in tile.rgba.as_chunks::<4>().0.iter().enumerate() {
                    let x = u32::from(col) * TILE + i as u32 % tile.width;
                    let y = u32::from(row) * TILE + i as u32 / tile.width;
                    let expected = if x + y < 4096 {
                        [255, 127, 127, 255]
                    } else {
                        [0, 0, 255, 255]
                    };
                    assert_eq!(*p, expected, "{w}x{h} at ({x},{y})");
                }
            }
            drop(saved);
            std::fs::remove_file(pdf).unwrap();
        }
    }

    #[test]
    fn tiled_jpeg_respects_all_exif_orientations() {
        let image = image::RgbImage::from_fn(17000, 32, |x, y| {
            image::Rgb([
                if x < 8500 { 240 } else { 10 },
                if y < 16 { 240 } else { 10 },
                10,
            ])
        });
        let bytes = raster::jpeg(&image, 95).unwrap();
        let path =
            std::env::temp_dir().join(format!("folio-exif-scroll-{}.jpg", std::process::id()));
        for orientation in 1..=8 {
            let mut exif = *b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
            exif[28] = orientation;
            let mut tagged = bytes.clone();
            tagged.splice(2..2, exif);
            std::fs::write(&path, tagged).unwrap();
            let fixture = open_path(path.clone());
            let bitmap = image_tile(&fixture, 1., 0, 0);
            let mut reference = image::DynamicImage::ImageRgb8(image.clone());
            reference
                .apply_orientation(image::metadata::Orientation::from_exif(orientation).unwrap());
            let reference = reference.into_rgb8();
            assert_eq!(fixture.doc.pages[0].width, reference.width() as f32);
            let i = (bitmap.width as usize * 5 + 5) * 4;
            for c in 0..3 {
                assert!(
                    bitmap.rgba[i + c].abs_diff(reference.get_pixel(5, 5)[c]) < 10,
                    "orientation {orientation}"
                );
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn wide_jpeg_renders_beyond_the_old_side_limit() {
        let path = std::env::temp_dir().join(format!("folio-wide-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(44531, 16, image::Rgb([30, 60, 180]))
            .save(&path)
            .unwrap();
        let fixture = open_path(path.clone());
        std::fs::remove_file(path).unwrap();
        assert_eq!(fixture.doc.pages[0].width, 44531.0);
        let bitmap = image_tile(&fixture, 1.0, 86, 0);
        assert!(
            bitmap
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] < 60 && p[2] > 140)
        );
    }

    fn image_tile(fixture: &Fixture, scale: f32, col: u16, row: u16) -> Bitmap {
        let key = TileKey {
            page: 0,
            scale: scale.to_bits(),
            col,
            row,
        };
        fixture.want(Wanted {
            tiles: vec![key],
            ..Wanted::default()
        });
        fixture.wait(|event| match event {
            Event::Tile { bitmap, .. } => Some(bitmap),
            _ => None,
        })
    }

    #[test]
    fn open_static_images_and_preserve_jpeg_print_size() {
        let root = std::env::temp_dir().join(format!("folio-image-formats-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for ext in ["png", "bmp", "gif", "webp", "tiff"] {
            let path = root.join(format!("sample.{ext}"));
            image::RgbImage::from_pixel(30, 20, image::Rgb([10, 60, 170]))
                .save(&path)
                .unwrap();
            let fixture = open_path(path);
            assert_eq!(fixture.doc.pages.len(), 1);
            assert!(fixture.doc.pages[0].width > fixture.doc.pages[0].height);
        }
        let path = root.join("a4.jpg");
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(file);
        encoder.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(300));
        encoder
            .encode(
                &vec![255; 2480 * 3508],
                2480,
                3508,
                image::ExtendedColorType::L8,
            )
            .unwrap();
        drop(encoder);
        let fixture = open_path(path);
        let dest = root.join("a4.pdf");
        fixture.engine.save(dest.clone());
        fixture.wait(|event| match event {
            Event::Saved { .. } => Some(()),
            _ => None,
        });
        drop(fixture);
        let saved = open_path(dest);
        let size = saved.doc.pages[0];
        assert!((size.width * 25.4 / 72. - 210.).abs() < 0.1);
        assert!((size.height * 25.4 / 72. - 297.).abs() < 0.1);
    }

    #[test]
    fn imported_images_survive_undo_redo_and_save_without_the_input_file() {
        let mut fixture = open_fixture();
        let image_path =
            std::env::temp_dir().join(format!("folio-import-{}.png", std::process::id()));
        let output_path = image_path.with_extension("pdf");
        image::RgbImage::from_fn(80, 40, |x, _| {
            if x < 40 {
                image::Rgb([230, 20, 30])
            } else {
                image::Rgb([10, 50, 220])
            }
        })
        .save(&image_path)
        .unwrap();
        fixture.engine.import_pages(ImportRequest {
            edit: EditRequest {
                doc: fixture.doc.id,
                sources: vec![0, 1, 2],
                rotations: vec![],
                crops: Vec::new(),
            },
            source: ImportSource::Files(vec![image_path.clone()]),
            slot: 1,
        });
        let (info, first, count) = fixture.wait(|event| match event {
            Event::Imported {
                info,
                first_source,
                count,
                slot,
                ..
            } => {
                assert_eq!(slot, 1);
                Some((info, first_source, count))
            }
            _ => None,
        });
        fixture.doc = info;
        assert_eq!((first, count), (3, 1));
        assert_eq!(fixture.doc.pages.len(), 4);
        assert_eq!(
            fixture.doc.pages[1],
            PageSize {
                width: 80.0,
                height: 40.0
            }
        );
        std::fs::remove_file(&image_path).unwrap();
        #[cfg(windows)]
        {
            let printed = output_path
                .with_file_name(format!("folio-insert-print-{}.pdf", std::process::id()));
            let target = print::Target::printer(
                "Microsoft Print to PDF",
                print::Selection::Pages(vec![1]),
                Some(printed.clone()),
            )
            .unwrap();
            let (print_tx, print_rx) = std::sync::mpsc::channel();
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            fixture.engine.print(target, cancel, move |event| {
                let _ = print_tx.send(event);
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                let remaining = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .expect("timed out waiting for PrintEvent::Finished");
                match print_rx
                    .recv_timeout(remaining)
                    .expect("print channel closed before Finished")
                {
                    PrintEvent::Finished {
                        cancelled: false, ..
                    } => break,
                    PrintEvent::Progress { .. } => continue,
                    other => panic!("unexpected print event: {other:?}"),
                }
            }
            let check = open_path(printed.clone());
            assert_eq!(check.doc.pages.len(), 1);
            assert!(
                page_text(&check, &check.doc, 0).trim().is_empty(),
                "the inserted image, not an on-disk text page, was printed"
            );
            drop(check);
            std::fs::remove_file(printed).unwrap();
        }
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![0, 1, 2],
            rotations: vec![],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Edited { info, .. } = event {
                Some(info)
            } else {
                None
            }
        });
        assert_eq!(fixture.doc.pages.len(), 3);
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![3, 2, 0, 1],
            rotations: vec![(3, 1)],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Edited { info, .. } = event {
                Some(info)
            } else {
                None
            }
        });
        assert_eq!(
            fixture.doc.pages[0],
            PageSize {
                width: 40.0,
                height: 80.0
            }
        );
        fixture.engine.save(output_path.clone());
        fixture.wait(|event| {
            if let Event::Saved { path, .. } = event {
                Some(path)
            } else {
                None
            }
        });
        drop(fixture);
        let reopened = open_path(output_path.clone());
        assert_eq!(reopened.doc.pages.len(), 4);
        assert_eq!(
            reopened.doc.pages[0],
            PageSize {
                width: 40.0,
                height: 80.0
            }
        );
        reopened.want(Wanted {
            tiles: vec![TileKey {
                page: 0,
                scale: 1.0_f32.to_bits(),
                col: 0,
                row: 0,
            }],
            ..Wanted::default()
        });
        let bitmap = reopened.wait(|event| {
            if let Event::Tile { bitmap, .. } = event {
                Some(bitmap)
            } else {
                None
            }
        });
        assert!(
            bitmap
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 210 && p[1] < 40 && p[2] < 50)
        );
        assert!(
            bitmap
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > 200 && p[0] < 30)
        );
        drop(reopened);
        std::fs::remove_file(output_path).unwrap();
    }

    #[test]
    fn whole_pdf_insertion_and_tail_deletion_use_current_page_content() {
        let mut fixture = open_fixture();
        let original = fixture.doc.clone();
        let first_text = page_text(&fixture, &original, 0);
        let last_text = page_text(&fixture, &original, 2);
        fixture.engine.import_pages(ImportRequest {
            edit: EditRequest {
                doc: fixture.doc.id,
                sources: vec![2, 0, 1],
                rotations: vec![],
                crops: Vec::new(),
            },
            source: ImportSource::Files(vec![fixture_path()]),
            slot: 1,
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Imported { info, count, .. } = event {
                assert_eq!(count, 3);
                Some(info)
            } else {
                None
            }
        });
        assert_eq!(fixture.doc.pages.len(), 6);
        assert_eq!(page_text(&fixture, &fixture.doc, 0), last_text);
        assert_eq!(page_text(&fixture, &fixture.doc, 1), first_text);
        assert_eq!(page_text(&fixture, &fixture.doc, 4), first_text);
        fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: vec![0, 1],
            rotations: vec![],
            crops: Vec::new(),
        });
        fixture.doc = fixture.wait(|event| {
            if let Event::Edited { info, .. } = event {
                Some(info)
            } else {
                None
            }
        });
        assert_eq!(fixture.doc.pages.len(), 2);
        assert_eq!(page_text(&fixture, &fixture.doc, 0), first_text);
    }

    #[test]
    fn reports_files_that_are_not_pdfs() {
        let (sender, events) = mpsc::channel();
        let engine = Engine::spawn(move |event| {
            let _ = sender.send(event);
        });

        let path = std::env::temp_dir().join(format!("folio-not-a-pdf-{}.txt", std::process::id()));
        std::fs::write(&path, "plain text").expect("write file");

        engine.open(path, None);

        match events.recv_timeout(Duration::from_secs(20)) {
            Ok(Event::OpenFailed { error, .. }) => assert!(error.contains("不是有效的 PDF")),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn crops_page_and_persists_across_save_and_undo() {
        let mut fixture = open_fixture();
        let original = fixture.doc.pages[0];

        let crop = NormalizedCrop::new(0.25, 0.1, 0.75, 0.6);
        let req = fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: (0..fixture.doc.pages.len() as u32).collect(),
            rotations: Vec::new(),
            crops: vec![(0, crop)],
        });
        let edited = fixture.wait(|event| match event {
            Event::Edited { request, info } if request == req => Some(info),
            _ => None,
        });
        let cropped = edited.pages[0];
        assert!(
            (cropped.width - original.width * 0.5).abs() < 1.0,
            "expected half width: got {}, orig {}",
            cropped.width,
            original.width
        );
        assert!(
            (cropped.height - original.height * 0.5).abs() < 1.0,
            "expected half height: got {}, orig {}",
            cropped.height,
            original.height
        );

        // Undo (empty crops) restores original dimensions before saving.
        fixture.doc = edited;
        let undo_req = fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: (0..fixture.doc.pages.len() as u32).collect(),
            rotations: Vec::new(),
            crops: Vec::new(),
        });
        let restored = fixture.wait(|event| match event {
            Event::Edited { request, info } if request == undo_req => Some(info),
            _ => None,
        });
        assert!((restored.pages[0].width - original.width).abs() < 1.0);
        assert!((restored.pages[0].height - original.height).abs() < 1.0);

        // Re-apply crop, save to a new file, and verify reopened dimensions match.
        fixture.doc = restored;
        let redo_req = fixture.engine.apply_edit(EditRequest {
            doc: fixture.doc.id,
            sources: (0..fixture.doc.pages.len() as u32).collect(),
            rotations: Vec::new(),
            crops: vec![(0, crop)],
        });
        fixture.doc = fixture.wait(|event| match event {
            Event::Edited { request, info } if request == redo_req => Some(info),
            _ => None,
        });

        let dest = std::env::temp_dir().join(format!(
            "folio-cropped-{}-{}.pdf",
            std::process::id(),
            next_request_id()
        ));
        fixture.engine.save(dest.clone());
        fixture.wait(|event| match event {
            Event::Saved { info, .. } if info.path == dest => Some(()),
            _ => None,
        });

        let reopened = open_path(dest.clone());
        assert!((reopened.doc.pages[0].width - cropped.width).abs() < 1.0);
        assert!((reopened.doc.pages[0].height - cropped.height).abs() < 1.0);
        let _ = std::fs::remove_file(&dest);
    }
}
