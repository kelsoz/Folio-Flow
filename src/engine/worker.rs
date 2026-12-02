use std::collections::{HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use pdfium_render::prelude::*;

use crate::trace;

use super::table::Rule;
use super::text::{self, Glyph, LINK_LIMIT, Rect, URI_LIMIT};
use super::{
    Bitmap, CopyRequest, DocInfo, EditRequest, Event, ImportRequest, Job, JobKind, Link,
    MATCH_LIMIT, Match, Open, OutlineItem, PageSize, PageText, SearchRequest, Shared,
    THUMBNAIL_WIDTH, TILE, Target, TileKey, Wanted, markdown, page_pixels, print, raster,
};

type Emit = Box<dyn Fn(Event) + Send>;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Parsed pages kept alive between tasks. Tiles of the same page arrive in
/// bursts, and re-parsing a content stream per tile would dominate. No more
/// than the pages around the view, though: a parsed page holds every image
/// on it decoded, which runs to megabytes each.
const PAGE_CACHE: usize = 4;

const OUTLINE_LIMIT: usize = 20_000;

/// Pages parsed through one handle on the document before it is replaced.
const RECYCLE_AFTER: u32 = 96;

/// Pages a search may rule out, from what it remembers of their text, before
/// it looks at the queue again.
const SEARCH_STRIDE: u32 = 256;

/// PDFium keeps state that every document in the process shares, and is not
/// thread safe. The bindings promise to serialise calls to it, but their lock
/// leaves out a good third of its functions, rendering among them; nor could
/// it cover the calls `print` makes to the library directly. So an engine
/// holds this for as long as it is in the library: for each task, and to
/// open and close a document.
///
/// The application has one engine, which never waits here. It is for where
/// there are several, as in the tests: without it they parse over each other
/// and documents come back missing pages, text or outline.
static EXCLUSIVE: Mutex<()> = Mutex::new(());
static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);

fn next_document_id() -> u64 {
    NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed)
}

fn exclusive() -> MutexGuard<'static, ()> {
    // There is nothing behind the lock for a panic to have left half done.
    EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn run(shared: Arc<Shared>, emit: Emit) {
    let pdfium = {
        let _exclusive = exclusive();

        pdfium()
    };
    trace::mark("engine: pdfium bound");

    let mut session: Option<Session<'_, '_>> = None;

    loop {
        let Some(Open {
            request,
            path,
            plan,
        }) = next_open(&shared)
        else {
            return;
        };

        let pdfium = match pdfium {
            Ok(pdfium) => pdfium,
            Err(error) => {
                emit(Event::OpenFailed {
                    request,
                    path,
                    error: error.clone(),
                });
                continue;
            }
        };

        let opened = {
            let _exclusive = exclusive();

            let opened = if crate::formats::is_image(&path) {
                open_image(pdfium, &path)
            } else {
                pdfium
                    .load_pdf_from_file(&path, None)
                    .map(|doc| (doc, None))
                    .map_err(|e| describe_open_error(&e))
            };
            opened.map(|(mut document, baseline)| {
                let loaded_annotations =
                    crate::annotation::pdf_sync::extract_and_strip_annotations(&mut document);
                (
                    Arc::new(describe(&document, next_document_id(), &path)),
                    document,
                    baseline,
                    loaded_annotations,
                )
            })
        };

        let (info, document, source_baseline, loaded_annotations) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                emit(Event::OpenFailed {
                    request,
                    path,
                    error,
                });
                if let Some(active) = session.as_mut() {
                    let exit = active.serve();
                    if session.is_some() {
                        let _exclusive = exclusive();
                        session.take();
                    }
                    if exit == Exit::Shutdown {
                        return;
                    }
                }
                continue;
            }
        };

        trace::mark("engine: document described");

        // A replacement owns the queue only after it has loaded. If it fails,
        // the previous session can continue serving the document still shown.
        let superseded = match shared.queue.lock() {
            Ok(mut queue) if queue.open.is_none() => {
                queue.doc = info.id;
                queue.wanted = plan.map(|plan| plan(&info)).unwrap_or_default();
                queue.copy = None;
                queue.search = None;
                queue.edit = None;
                queue.import = None;
                queue.jobs.clear();
                false
            }
            _ => true,
        };
        if superseded {
            let _exclusive = exclusive();
            drop((document, source_baseline));
            continue;
        }

        {
            let _exclusive = exclusive();
            session.take();
        }

        session = Some(Session {
            pdfium,
            pages: VecDeque::new(),
            document,
            modified: source_baseline.is_some(),
            source_baseline,
            parsed: 0,
            scratch: None,
            haystacks: (0..info.pages.len()).map(|_| None).collect(),
            source_outline: info.outline.clone(),
            source_title: info.title.clone(),
            info,
            shared: &shared,
            emit: &emit,
            sent: VecDeque::new(),
            tiles_sent: 0,
            lcd_text: shared.lcd_text.load(Ordering::Relaxed),
            copy: None,
            search: None,
            job: None,
        });

        let opened_info = session.as_ref().expect("session installed").info.clone();
        emit(Event::Opened {
            request,
            info: opened_info.clone(),
        });
        if !loaded_annotations.pages.is_empty() || !loaded_annotations.visible {
            emit(Event::AnnotationsLoaded {
                doc: opened_info.id,
                loaded: loaded_annotations,
            });
        }

        let exit = session.as_mut().expect("session installed").serve();

        // Closing the document and its pages is a call into the library too.
        // Keep it alive across a replacement attempt so a failed load can
        // resume the document the UI is still showing.
        {
            let _exclusive = exclusive();

            if exit != Exit::Reopen {
                session.take();
            }
        }

        if exit == Exit::Shutdown {
            return;
        }
    }
}

/// PDFium can be bound once per process, so every engine shares this
/// instance. The bindings serialise calls internally.
pub(super) fn pdfium() -> &'static Result<Pdfium, String> {
    static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();

    PDFIUM.get_or_init(load_pdfium)
}

fn load_pdfium() -> Result<Pdfium, String> {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));

    let try_dir = |dir: &Path| {
        Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(dir)).ok()
    };

    #[cfg(debug_assertions)]
    let dev_fallback = || {
        let vendor_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/pdfium");
        let arch_dir = if cfg!(target_os = "windows") {
            "x86_64-pc-windows-msvc"
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "aarch64-apple-darwin"
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            "x86_64-apple-darwin"
        } else {
            "x86_64-unknown-linux-gnu"
        };
        try_dir(&vendor_root.join(arch_dir))
    };
    #[cfg(not(debug_assertions))]
    let dev_fallback = || None;

    let bindings = beside_exe
        .as_deref()
        .and_then(try_dir)
        .or_else(dev_fallback)
        .map(Ok)
        .unwrap_or_else(Pdfium::bind_to_system_library)
        .map_err(|error| {
            format!(
                "Could not load the PDFium library ({error}). \
                 It should sit next to the application executable."
            )
        })?;

    Ok(Pdfium::new(bindings))
}

/// Blocks until a document should be opened. `None` means shut down.
fn next_open(shared: &Shared) -> Option<Open> {
    let mut queue = shared.queue.lock().ok()?;

    loop {
        if queue.shutdown {
            return None;
        }

        if let Some(open) = queue.open.take() {
            return Some(open);
        }

        // No session is active, so nothing else in the queue can be served.
        queue.close = false;
        queue.wanted = Wanted::default();
        queue.copy = None;
        queue.search = None;
        queue.edit = None;
        queue.import = None;
        queue.jobs.clear();

        queue = shared.wake.wait(queue).ok()?;
    }
}

fn open_image<'p>(
    pdfium: &'p Pdfium,
    path: &Path,
) -> Result<(PdfDocument<'p>, Option<PdfDocument<'p>>), String> {
    let mut source = pdfium.create_new_pdf().map_err(|e| e.to_string())?;
    raster::append_image_file(&mut source, path)?;
    let bytes = source.save_to_bytes().map_err(|e| e.to_string())?;
    let document = pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .map_err(|e| e.to_string())?;
    Ok((document, Some(source)))
}

fn describe_open_error(error: &PdfiumError) -> String {
    match error {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            crate::i18n::pick("此文档有密码保护。", "This document is password-protected.").into()
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            crate::i18n::pick(
                "此文件不是有效的 PDF，或已损坏。",
                "This file is not a valid PDF or is corrupted.",
            )
            .into()
        }
        PdfiumError::IoError(error) => error.to_string(),
        other => format!("{other:?}"),
    }
}

fn describe(document: &PdfDocument, id: u64, path: &Path) -> DocInfo {
    let pages = document
        .pages()
        .page_sizes()
        .unwrap_or_default()
        .iter()
        .map(|rect| PageSize {
            width: rect.width().value.max(1.0),
            height: rect.height().value.max(1.0),
        })
        .collect();

    let title = document
        .metadata()
        .get(PdfDocumentMetadataTagType::Title)
        .map(|tag| tag.value().trim().to_owned())
        .filter(|title| !title.is_empty())
        .or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();

    let mut outline = Vec::new();

    if let Some(root) = document.bookmarks().root() {
        collect_outline(root, 0, &mut outline);
    }

    DocInfo {
        id,
        path: path.to_path_buf(),
        title,
        pages,
        outline,
    }
}

fn collect_outline(first: PdfBookmark, depth: u16, out: &mut Vec<OutlineItem>) {
    let mut next = Some(first);

    while let Some(bookmark) = next {
        if out.len() >= OUTLINE_LIMIT || depth > 32 {
            return;
        }

        out.push(OutlineItem {
            title: bookmark
                .title()
                .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default(),
            depth,
            page: bookmark
                .destination()
                .and_then(|destination| destination.page_index().ok())
                .map(|index| index as u32),
        });

        if let Some(child) = bookmark.first_child() {
            collect_outline(child, depth + 1, out);
        }

        next = bookmark.next_sibling();
    }
}

#[derive(PartialEq)]
enum Exit {
    /// Another document is waiting in the queue.
    Reopen,
    /// The active document was closed without shutting down the worker.
    Close,
    Shutdown,
}

/// Maximum full-page pixel area eligible for single-pass whole-page rendering
/// followed by in-memory tile slicing (~32 MiB temporary RGBA buffer). Above
/// this threshold (e.g. high zoom), tiles are rendered individually so peak
/// memory stays strictly bounded.
const WHOLE_PAGE_RENDER_MAX_PIXELS: u64 = 8_000_000;

enum Task {
    /// Nothing is left to do: let go of what the work needed.
    Tidy,
    /// One or more tiles on the same `(page, scale)`, an optional thumbnail
    /// for that page, and how many tiles the UI had taken in when it asked.
    Tiles {
        keys: Vec<TileKey>,
        also_thumbnail: bool,
        received: u64,
    },
    Text(u32),
    Thumbnail(u32),
    Copy(CopyRequest),
    CopyStep,
    Search(SearchRequest),
    SearchStep,
    Edit((u64, EditRequest)),
    Import((u64, ImportRequest)),
    Start(Job),
    Step,
}

struct Copy {
    request: CopyRequest,
    page: u32,
    out: String,
}

struct Search {
    id: u64,
    needle: text::Needle,
    from: u32,
    /// Pages searched so far.
    done: u32,
    found: usize,
}

enum Active<'p> {
    Raster {
        request: u64,
        dest: PathBuf,
        settings: raster::Settings,
        pages: Vec<u32>,
        done: usize,
        output: raster::Output<'p>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    },
    Estimate {
        request: u64,
        settings: raster::Settings,
        samples: Vec<u32>,
        done: usize,
        bytes: u64,
        area: f64,
    },
    Export {
        request: u64,
        dest: PathBuf,
        targets: Vec<u32>,
        done: usize,
        pages: Vec<markdown::Page>,
    },
    Print {
        request: u64,
        session: print::Session,
    },
    Save {
        request: u64,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    },
    Extract {
        request: u64,
        dest: PathBuf,
        total: u32,
        output: PdfDocument<'p>,
    },
    Compact {
        request: u64,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    },
}

impl Active<'_> {
    fn kind(&self) -> JobKind {
        match self {
            Active::Raster { .. } | Active::Estimate { .. } => JobKind::Raster,
            Active::Export { .. } => JobKind::Export,
            Active::Print { .. } => JobKind::Print,
            Active::Save { .. } => JobKind::Save,
            Active::Extract { .. } => JobKind::Extract,
            Active::Compact { .. } => JobKind::Compact,
        }
    }
}

struct Session<'s, 'p> {
    pdfium: &'p Pdfium,
    /// Parsed pages of `document`, most recently used first. Declared, and
    /// so dropped, ahead of it.
    pages: VecDeque<(u32, PdfPage<'p>)>,
    /// PDFium keeps what it has parsed of a document for as long as the
    /// document is open, which once every page has been read comes to more
    /// than the file itself. So no handle is kept for long: this one is
    /// traded for a fresh one every [`RECYCLE_AFTER`] pages.
    document: PdfDocument<'p>,
    source_baseline: Option<PdfDocument<'p>>,
    modified: bool,
    /// Pages parsed through `document` since it was opened.
    parsed: u32,
    /// A second handle on the file, for work that walks the whole document.
    /// It is closed as soon as the work is done.
    scratch: Option<PdfDocument<'p>>,
    /// The text of each page searched so far, as search sees it.
    haystacks: Vec<Option<text::Haystack>>,
    source_outline: Vec<OutlineItem>,
    source_title: String,
    info: Arc<DocInfo>,
    shared: &'s Shared,
    emit: &'s Emit,
    /// Tiles sent that the UI is not known to have taken in yet, each with
    /// its place in the count of all sent. See [`Wanted::received`].
    sent: VecDeque<(TileKey, u64)>,
    tiles_sent: u64,
    lcd_text: bool,
    copy: Option<Copy>,
    search: Option<Search>,
    job: Option<Active<'p>>,
}

impl<'p> Session<'_, 'p> {
    fn serve(&mut self) -> Exit {
        loop {
            let task = {
                let Ok(mut queue) = self.shared.queue.lock() else {
                    return Exit::Shutdown;
                };

                loop {
                    if queue.shutdown {
                        return Exit::Shutdown;
                    }

                    if queue.open.is_some() {
                        return Exit::Reopen;
                    }

                    if queue.close {
                        queue.close = false;
                        return Exit::Close;
                    }

                    // Left over from a document that has since been replaced.
                    if queue.doc != self.info.id {
                        queue.wanted = Wanted::default();
                    }

                    if !queue.wanted.tiles.is_empty() {
                        let first = queue.wanted.tiles.remove(0);
                        let received = queue.wanted.received;
                        let mut keys = vec![first];
                        let mut also_thumbnail = false;

                        if let Some(size) = self.size(first.page) {
                            let (pw, ph) = page_pixels(size, first.scale());
                            if (pw as u64).saturating_mul(ph as u64) <= WHOLE_PAGE_RENDER_MAX_PIXELS
                            {
                                let mut i = 0;
                                while i < queue.wanted.tiles.len() {
                                    let candidate = queue.wanted.tiles[i];
                                    if candidate.page == first.page
                                        && candidate.scale == first.scale
                                    {
                                        keys.push(queue.wanted.tiles.remove(i));
                                    } else {
                                        i += 1;
                                    }
                                }
                                if let Some(pos) = queue
                                    .wanted
                                    .thumbnails
                                    .iter()
                                    .position(|&p| p == first.page)
                                {
                                    queue.wanted.thumbnails.remove(pos);
                                    also_thumbnail = true;
                                }
                            }
                        }

                        break Task::Tiles {
                            keys,
                            also_thumbnail,
                            received,
                        };
                    }

                    if !queue.wanted.texts.is_empty() {
                        break Task::Text(queue.wanted.texts.remove(0));
                    }

                    // A copy is interactive, so it runs ahead of long jobs.
                    if let Some(request) = queue.copy.take() {
                        break Task::Copy(request);
                    }

                    if self.copy.is_some() {
                        break Task::CopyStep;
                    }

                    // So is a search: its results show as the query is typed.
                    if let Some(request) = queue.search.take() {
                        break Task::Search(request);
                    }

                    if self.search.is_some() {
                        break Task::SearchStep;
                    }

                    if self.job.is_some() {
                        break Task::Step;
                    }

                    if let Some(import) = queue.import.take() {
                        break Task::Import(import);
                    }
                    if let Some(edit) = queue.edit.take() {
                        break Task::Edit(edit);
                    }

                    if let Some(job) = queue.jobs.pop_front() {
                        break Task::Start(job);
                    }

                    if !queue.wanted.thumbnails.is_empty() {
                        break Task::Thumbnail(queue.wanted.thumbnails.remove(0));
                    }

                    if self.scratch.is_some() || self.parsed >= RECYCLE_AFTER {
                        break Task::Tidy;
                    }

                    let Ok(guard) = self.shared.wake.wait(queue) else {
                        return Exit::Shutdown;
                    };
                    queue = guard;
                }
            };

            let _exclusive = exclusive();

            match task {
                Task::Tidy => self.tidy(),
                Task::Tiles {
                    keys,
                    also_thumbnail,
                    received,
                } => self.tiles(keys, also_thumbnail, received),
                Task::Text(page) => self.text(page),
                Task::Thumbnail(page) => self.thumbnail(page),
                Task::Copy(request) => {
                    self.copy = Some(Copy {
                        page: request.from.page,
                        request,
                        out: String::new(),
                    });
                }
                Task::CopyStep => self.copy_step(),
                Task::Search(request) => {
                    let last = (self.info.pages.len() as u32).saturating_sub(1);

                    self.search = text::Needle::new(&request.query).map(|needle| Search {
                        id: request.id,
                        needle,
                        from: request.from.min(last),
                        done: 0,
                        found: 0,
                    });
                }
                Task::SearchStep => self.search_step(),
                Task::Edit(edit) => self.apply_edit(edit),
                Task::Import(import) => self.import_pages(import),
                Task::Start(job) => self.start(job),
                Task::Step => self.step(),
            }
        }
    }

    fn page(&mut self, index: u32) -> Option<&PdfPage<'p>> {
        if let Some(position) = self.pages.iter().position(|(page, _)| *page == index) {
            if position != 0 {
                let entry = self.pages.remove(position)?;
                self.pages.push_front(entry);
            }
        } else {
            let page = self.document.pages().get(index as PdfPageIndex).ok()?;

            self.parsed += 1;
            self.pages.push_front((index, page));
            self.pages.truncate(PAGE_CACHE);
        }

        self.pages.front().map(|(_, page)| page)
    }

    /// Lets go of what PDFium has built up, now that nothing is waiting.
    fn tidy(&mut self) {
        self.scratch = None;

        if self.parsed < RECYCLE_AFTER {
            return;
        }

        self.parsed = 0;

        // Should the file have gone, or been replaced by another, since it
        // was opened, the handle that has it open carries on.
        let fresh = if self.modified {
            self.document
                .save_to_bytes()
                .and_then(|bytes| self.pdfium.load_pdf_from_byte_vec(bytes, None))
        } else {
            self.pdfium.load_pdf_from_file(&self.info.path, None)
        };
        if let Ok(mut fresh) = fresh
            && fresh.pages().len() as usize == self.info.pages.len()
        {
            if !self.modified {
                let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut fresh);
            }
            self.pages.clear();
            self.document = fresh;
        }
    }

    /// Loads a page for a pass over the whole document: from the cache if
    /// it happens to be there, and otherwise through the scratch handle,
    /// without keeping it. Caching it would push out the pages on screen.
    fn with_passing_page<T>(&mut self, index: u32, f: impl FnOnce(&PdfPage) -> T) -> Option<T> {
        if let Some((_, page)) = self.pages.iter().find(|(page, _)| *page == index) {
            return Some(f(page));
        }

        if !self.modified && self.scratch.is_none() {
            self.scratch = self
                .pdfium
                .load_pdf_from_file(&self.info.path, None)
                .ok()
                .filter(|scratch| scratch.pages().len() as usize == self.info.pages.len());
        }

        // The file may have gone since it was opened; the handle that has
        // it open still works.
        let document = self.scratch.as_ref().unwrap_or(&self.document);
        let page = document.pages().get(index as PdfPageIndex).ok()?;

        Some(f(&page))
    }

    fn size(&self, page: u32) -> Option<PageSize> {
        self.info.pages.get(page as usize).copied()
    }

    fn tiles(&mut self, keys: Vec<TileKey>, also_thumbnail: bool, received: u64) {
        let Some(&first) = keys.first() else {
            return;
        };

        let lcd_text = self.shared.lcd_text.load(Ordering::Relaxed);
        if self.lcd_text != lcd_text {
            self.lcd_text = lcd_text;
            self.sent.clear();
        }

        // What the UI had by the time it asked is no longer on its way; if
        // it asks for any of that, it has let go of it since.
        while self
            .sent
            .front()
            .is_some_and(|(_, place)| *place <= received)
        {
            self.sent.pop_front();
        }

        let Some(size) = self.size(first.page) else {
            return;
        };
        let (width, height) = page_pixels(size, first.scale());

        let mut pending: Vec<TileKey> = Vec::with_capacity(keys.len());
        for key in keys {
            if self.sent.iter().any(|(sent, _)| *sent == key) || pending.contains(&key) {
                continue;
            }
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            if x < width && y < height {
                pending.push(key);
            }
        }

        if pending.is_empty() {
            if also_thumbnail {
                self.thumbnail(first.page);
            }
            return;
        }

        let lcd_text = self.lcd_text;
        let doc_id = self.info.id;

        if pending.len() == 1 && !also_thumbnail {
            let key = pending[0];
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            let region = Region {
                page_width: width,
                page_height: height,
                x,
                y,
                width: TILE.min(width - x),
                height: TILE.min(height - y),
            };
            let Some(page) = self.page(key.page) else {
                return;
            };
            if let Some(bitmap) = render(page, region, lcd_text) {
                trace::mark("engine: first tile rendered");
                self.tiles_sent += 1;
                self.sent.push_back((key, self.tiles_sent));

                (self.emit)(Event::Tile {
                    doc: doc_id,
                    key,
                    bitmap,
                });
            }
            return;
        }

        // Single-pass whole-page render + fast in-memory tile slicing: avoids
        // re-decoding huge embedded images (e.g. 50+ MP scanned JPEGs that
        // exceed PDFium's internal image cache) once per 510x510 tile.
        let full_region = Region {
            page_width: width,
            page_height: height,
            x: 0,
            y: 0,
            width,
            height,
        };
        let Some(page) = self.page(first.page) else {
            return;
        };
        let Some(full_bitmap) = render(page, full_region, lcd_text) else {
            return;
        };

        if also_thumbnail {
            let scale = THUMBNAIL_WIDTH as f32 / size.width;
            let (thumb_w, thumb_h) = page_pixels(size, scale);
            let thumb_h = thumb_h.min(THUMBNAIL_WIDTH * 8);
            let thumb = downsample_bitmap(&full_bitmap, thumb_w, thumb_h);
            (self.emit)(Event::Thumbnail {
                doc: doc_id,
                page: first.page,
                bitmap: thumb,
            });
        }

        for key in pending {
            let x = key.col as u32 * TILE;
            let y = key.row as u32 * TILE;
            let tw = TILE.min(width - x);
            let th = TILE.min(height - y);
            let bitmap = slice_bitmap(&full_bitmap, x, y, tw, th);
            trace::mark("engine: first tile rendered");
            self.tiles_sent += 1;
            self.sent.push_back((key, self.tiles_sent));
            (self.emit)(Event::Tile {
                doc: doc_id,
                key,
                bitmap,
            });
        }
    }

    fn thumbnail(&mut self, index: u32) {
        let Some(size) = self.size(index) else {
            return;
        };

        let scale = THUMBNAIL_WIDTH as f32 / size.width;
        let (width, height) = page_pixels(size, scale);
        // Guard against absurdly tall pages.
        let height = height.min(THUMBNAIL_WIDTH * 8);

        let region = Region {
            page_width: width,
            page_height: height,
            x: 0,
            y: 0,
            width,
            height,
        };

        // A thumbnail is all that is wanted of most pages it is asked for,
        // so the page is not kept for more: see `PAGE_CACHE`.
        let bitmap = match self.pages.iter().find(|(page, _)| *page == index) {
            Some((_, page)) => render(page, region, false),
            None => {
                self.parsed += 1;
                self.document
                    .pages()
                    .get(index as PdfPageIndex)
                    .ok()
                    .and_then(|page| render(&page, region, false))
            }
        };

        if let Some(bitmap) = bitmap {
            (self.emit)(Event::Thumbnail {
                doc: self.info.id,
                page: index,
                bitmap,
            });
        }
    }

    fn text(&mut self, index: u32) {
        let info = self.info.clone();
        // The links come with the text of a page on show, and with no other:
        // nothing that reads the whole document has a use for them.
        let text = self.page(index).and_then(|page| {
            let mut text = extract(page, false)?;

            let width = info
                .pages
                .get(index as usize)
                .map_or(0.0, |size| size.width);

            text.set_links(links(page, &info.pages), width);
            Some(text)
        });

        // A page that could not be read is not remembered as blank: that
        // would rule it out of every search to come.
        if let Some(text) = &text {
            self.remember(index, text);
        }

        let text = text.unwrap_or_default();

        (self.emit)(Event::Text {
            doc: self.info.id,
            page: index,
            text: Arc::new(text),
        });
    }

    /// Keeps what a search needs of a page's text, for the searches to come.
    fn remember(&mut self, index: u32, text: &PageText) {
        if let Some(haystack @ None) = self.haystacks.get_mut(index as usize) {
            *haystack = Some(text.haystack());
        }
    }

    fn saved_info(&self, path: &Path) -> DocInfo {
        let mut info = describe(&self.document, self.info.id, path);
        info.title = self.info.title.clone();
        info.outline = self.info.outline.clone();
        info
    }

    fn reset_document_state(&mut self, page_count: usize) {
        self.pages.clear();
        self.scratch = None;
        self.parsed = 0;
        self.sent.clear();
        self.haystacks = (0..page_count).map(|_| None).collect();
    }

    fn replace_document(&mut self, temp: &Path, dest: &Path) -> Result<(), String> {
        let recovery = self.document.save_to_bytes().map_err(|e| e.to_string())?;
        self.pages.clear();
        self.scratch = None;

        let placeholder = match self.pdfium.create_new_pdf() {
            Ok(document) => document,
            Err(error) => {
                let _ = fs::remove_file(temp);
                return Err(match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!("无法关闭先前的 PDF：{error}"),
                    crate::i18n::Language::En => format!("Could not close previous PDF: {error}"),
                });
            }
        };
        let previous = std::mem::replace(&mut self.document, placeholder);
        drop(previous);

        if let Err(error) = publish_save(temp, dest) {
            self.document = self
                .pdfium
                .load_pdf_from_byte_vec(recovery, None)
                .map_err(|e| match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!(
                        "保存失败，无法恢复编辑内容：{e}；临时副本位于 {}",
                        temp.display()
                    ),
                    crate::i18n::Language::En => format!(
                        "Save failed and edits could not be restored: {e}; temporary copy at {}",
                        temp.display()
                    ),
                })?;
            self.reset_document_state(self.info.pages.len());
            let _ = fs::remove_file(temp);
            return Err(error);
        }

        let mut reopened = self
            .pdfium
            .load_pdf_from_file(dest, None)
            .or_else(|_| self.pdfium.load_pdf_from_byte_vec(recovery, None))
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法重新打开保存后的 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not reopen saved PDF: {error}"),
            })?;
        let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut reopened);
        self.document = reopened;
        self.reset_document_state(self.info.pages.len());
        Ok(())
    }

    fn document_with_annotations(
        &self,
        annotations: Option<&crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> Result<Option<PdfDocument<'p>>, String> {
        let Some(snapshot) = annotations.filter(|s| s.has_any_annotations()) else {
            return Ok(None);
        };
        let bytes = self.document.save_to_bytes().map_err(|e| e.to_string())?;
        let mut copy = self
            .pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| e.to_string())?;
        crate::annotation::pdf_sync::apply_annotations_to_document(
            &mut copy,
            snapshot,
            crate::annotation::rasterize::STAMP_DPI,
        )?;
        Ok(Some(copy))
    }

    fn save_current(
        &mut self,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
    ) -> Result<Arc<DocInfo>, String> {
        if crate::formats::is_image(&self.info.path)
            && (!crate::formats::is_pdf(&dest) || same_file(&dest, &self.info.path))
        {
            return Err(crate::i18n::pick(
                "请选择新的 PDF 文件，原图不能被覆盖",
                "Choose a new PDF file to preserve the source image",
            )
            .into());
        }
        let stamped = self.document_with_annotations(annotations.as_ref())?;
        let doc_to_save = stamped.as_ref().unwrap_or(&self.document);
        if same_file(&dest, &self.info.path) {
            let temp = stage_save(doc_to_save, &dest)?;
            drop(stamped);
            self.replace_document(&temp, &dest)?;
        } else {
            atomic_save(doc_to_save, &dest)?;
        }

        let info = Arc::new(self.saved_info(&dest));
        self.source_outline = info.outline.clone();
        self.source_title = info.title.clone();
        self.info = info.clone();
        self.source_baseline = None;
        self.modified = false;
        Ok(info)
    }

    fn apply_edit(&mut self, (request, edit): (u64, EditRequest)) {
        if edit.doc != self.info.id {
            return;
        }

        match self.rebuild(&edit.sources, &edit.rotations) {
            Ok(document) => {
                let mut info = describe(&document, next_document_id(), &self.info.path);
                info.title = self.source_title.clone();
                info.outline = remap_outline(&self.source_outline, &edit.sources);

                self.pages.clear();
                self.document = document;
                self.modified = true;
                self.scratch = None;
                self.parsed = 0;
                self.sent.clear();
                self.tiles_sent = 0;
                self.copy = None;
                self.search = None;
                self.haystacks = (0..info.pages.len()).map(|_| None).collect();
                self.info = Arc::new(info);

                if let Ok(mut queue) = self.shared.queue.lock() {
                    queue.doc = self.info.id;
                    queue.wanted = Wanted::default();
                }

                (self.emit)(Event::Edited {
                    request,
                    info: self.info.clone(),
                });
            }
            Err(error) => (self.emit)(Event::EditFailed {
                request,
                doc: edit.doc,
                error,
            }),
        }
    }

    fn rebuild(&self, sources: &[u32], rotations: &[(u32, u8)]) -> Result<PdfDocument<'p>, String> {
        let baseline = if let Some(source) = &self.source_baseline {
            self.pdfium
                .load_pdf_from_byte_vec(source.save_to_bytes().map_err(|e| e.to_string())?, None)
        } else {
            self.pdfium.load_pdf_from_file(&self.info.path, None)
        }
        .map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法重新加载源 PDF：{error}"),
            crate::i18n::Language::En => format!("Could not reload source PDF: {error}"),
        })?;
        self.rebuild_from(baseline, sources, rotations)
    }

    fn rebuild_from(
        &self,
        baseline: PdfDocument<'p>,
        sources: &[u32],
        rotations: &[(u32, u8)],
    ) -> Result<PdfDocument<'p>, String> {
        let page_count = baseline.pages().len() as u32;

        if sources.is_empty() || sources.len() > page_count as usize {
            return Err(crate::i18n::pick(
                "PDF 必须至少保留一页。",
                "A PDF must keep at least one page.",
            )
            .into());
        }

        let unique: HashSet<_> = sources.iter().copied().collect();
        if unique.len() != sources.len() || sources.iter().any(|source| *source >= page_count) {
            return Err(crate::i18n::pick(
                "所选页面已失效。",
                "Selected pages are no longer valid.",
            )
            .into());
        }
        if rotations
            .iter()
            .any(|(source, turns)| *source >= page_count || *turns >= 4)
        {
            return Err(crate::i18n::pick(
                "页面旋转参数已失效。",
                "Page rotation parameters are invalid.",
            )
            .into());
        }

        if sources.len() == page_count as usize && sources.iter().copied().eq(0..page_count) {
            let mut output = baseline;
            for (source, turns) in rotations {
                let mut page =
                    output
                        .pages_mut()
                        .get(*source as PdfPageIndex)
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => {
                                format!("无法旋转第 {} 页：{error}", source + 1)
                            }
                            crate::i18n::Language::En => {
                                format!("Could not rotate page {}: {error}", source + 1)
                            }
                        })?;
                let original = page.rotation().unwrap_or(PdfPageRenderRotation::None);
                page.set_rotation(rotate(original, *turns));
            }
            let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut output);
            return Ok(output);
        }

        let mut output =
            self.pdfium
                .create_new_pdf()
                .map_err(|error| match crate::i18n::current() {
                    crate::i18n::Language::Zh => format!("无法创建编辑后的 PDF：{error}"),
                    crate::i18n::Language::En => format!("Could not create edited PDF: {error}"),
                })?;

        let range = sources
            .iter()
            .map(|source| (source + 1).to_string())
            .collect::<Vec<_>>()
            .join(",");
        output
            .pages_mut()
            .copy_pages_from_document(&baseline, &range, 0)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法复制所选页面：{error}"),
                crate::i18n::Language::En => format!("Could not copy selected pages: {error}"),
            })?;

        for (slot, source) in sources.iter().copied().enumerate() {
            if let Some((_, turns)) = rotations.iter().find(|(page, _)| *page == source) {
                let mut page = output
                    .pages_mut()
                    .get(slot as PdfPageIndex)
                    .map_err(|error| match crate::i18n::current() {
                        crate::i18n::Language::Zh => {
                            format!("无法旋转第 {} 页：{error}", slot + 1)
                        }
                        crate::i18n::Language::En => {
                            format!("Could not rotate page {}: {error}", slot + 1)
                        }
                    })?;
                let original = page.rotation().unwrap_or(PdfPageRenderRotation::None);
                page.set_rotation(rotate(original, *turns));
            }
        }

        let _ = crate::annotation::pdf_sync::extract_and_strip_annotations(&mut output);
        Ok(output)
    }

    fn import_pages(&mut self, (id, request): (u64, ImportRequest)) {
        if request.edit.doc != self.info.id {
            return;
        }
        let result = (|| {
            let baseline = if let Some(source) = &self.source_baseline {
                self.pdfium.load_pdf_from_byte_vec(
                    source.save_to_bytes().map_err(|e| e.to_string())?,
                    None,
                )
            } else {
                self.pdfium.load_pdf_from_file(&self.info.path, None)
            }
            .map_err(|e| e.to_string())?;
            let mut combined = self.pdfium.create_new_pdf().map_err(|e| e.to_string())?;
            let first_source = baseline.pages().len() as u32;
            combined
                .pages_mut()
                .append(&baseline)
                .map_err(|e| e.to_string())?;
            match &request.source {
                super::ImportSource::File(path) => {
                    let extension = path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    if extension == "pdf" {
                        let incoming = self
                            .pdfium
                            .load_pdf_from_file(path, None)
                            .map_err(|e| describe_open_error(&e))?;
                        if first_source + incoming.pages().len() as u32 > u16::MAX as u32 {
                            return Err(crate::i18n::pick(
                                "合并后的 PDF 页数超出支持范围",
                                "Combined PDF exceeds the maximum supported page count",
                            )
                            .into());
                        }
                        combined
                            .pages_mut()
                            .append(&incoming)
                            .map_err(|e| e.to_string())?;
                    } else {
                        if first_source == u16::MAX as u32 {
                            return Err(crate::i18n::pick(
                                "PDF 页数超出支持范围",
                                "PDF exceeds the maximum supported page count",
                            )
                            .into());
                        }
                        raster::append_image_file(&mut combined, path)?;
                    }
                }
                super::ImportSource::Blank {
                    width_pt,
                    height_pt,
                } => {
                    if first_source == u16::MAX as u32 {
                        return Err(crate::i18n::pick(
                            "PDF 页数超出支持范围",
                            "PDF exceeds the maximum supported page count",
                        )
                        .into());
                    }
                    combined
                        .pages_mut()
                        .create_page_at_end(PdfPagePaperSize::Custom(
                            PdfPoints::new(width_pt.max(72.0)),
                            PdfPoints::new(height_pt.max(72.0)),
                        ))
                        .map_err(|e| e.to_string())?;
                }
            }
            let count = combined.pages().len() as u32 - first_source;
            if count == 0 {
                return Err(crate::i18n::pick(
                    "拖入的文件没有可插入页面",
                    "Dropped file contains no insertable pages",
                )
                .into());
            }
            if request.slot as usize > request.edit.sources.len() {
                return Err(crate::i18n::pick(
                    "插入位置已失效",
                    "Insertion position is no longer valid",
                )
                .into());
            }
            let mut sources = request.edit.sources.clone();
            sources.splice(
                request.slot as usize..request.slot as usize,
                first_source..first_source + count,
            );
            let copy = self
                .pdfium
                .load_pdf_from_byte_vec(combined.save_to_bytes().map_err(|e| e.to_string())?, None)
                .map_err(|e| e.to_string())?;
            let document = self.rebuild_from(copy, &sources, &request.edit.rotations)?;
            let mut info = describe(&document, next_document_id(), &self.info.path);
            info.title = self.source_title.clone();
            info.outline = remap_outline(&self.source_outline, &sources);
            self.reset_document_state(info.pages.len());
            self.tiles_sent = 0;
            self.document = document;
            self.source_baseline = Some(combined);
            self.modified = true;
            self.copy = None;
            self.search = None;
            self.info = Arc::new(info);
            if let Ok(mut queue) = self.shared.queue.lock() {
                queue.doc = self.info.id;
                queue.wanted = Wanted::default();
            }
            (self.emit)(Event::Imported {
                request: id,
                info: self.info.clone(),
                first_source,
                count,
                slot: request.slot,
            });
            Ok(())
        })();
        if let Err(error) = result {
            (self.emit)(Event::EditFailed {
                request: id,
                doc: request.edit.doc,
                error,
            });
        }
    }

    fn start(&mut self, job: Job) {
        let page_count = self.info.pages.len() as u32;

        self.job = Some(match job {
            Job::Raster {
                request,
                dest,
                settings,
                pages,
                annotations,
            } => {
                let same_path = same_file(&dest, &self.info.path);
                if same_path {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Raster,
                        error: crate::i18n::pick(
                            "请选择新路径，纯图 PDF 不覆盖源文档",
                            "Please choose a new path; image-only PDF does not overwrite the source document",
                        )
                        .into(),
                    });
                    return;
                }
                let pages = match resolve_export_pages(pages, page_count) {
                    Ok(pages) => pages,
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Raster,
                            error,
                        });
                        return;
                    }
                };
                match raster::Output::new(self.pdfium, &dest, settings.format) {
                    Ok(output) => Active::Raster {
                        request,
                        dest,
                        settings,
                        pages,
                        done: 0,
                        output,
                        annotations,
                    },
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Raster,
                            error,
                        });
                        return;
                    }
                }
            }
            Job::Estimate { request, settings } => {
                let mut samples = vec![0, page_count / 2, page_count.saturating_sub(1)];
                samples.sort_unstable();
                samples.dedup();
                Active::Estimate {
                    request,
                    settings,
                    samples,
                    done: 0,
                    bytes: 0,
                    area: 0.0,
                }
            }
            Job::Export {
                request,
                dest,
                pages,
            } => {
                if same_file(&dest, &self.info.path) {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Export,
                        error: crate::i18n::pick(
                            "请选择其他路径，Markdown 导出不覆盖源文档。",
                            "Please choose a different path; Markdown export does not overwrite the source document.",
                        )
                        .into(),
                    });
                    return;
                }
                let targets = match resolve_export_pages(pages, page_count) {
                    Ok(targets) => targets,
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Export,
                            error,
                        });
                        return;
                    }
                };
                Active::Export {
                    request,
                    dest,
                    done: 0,
                    pages: Vec::with_capacity(targets.len()),
                    targets,
                }
            }
            Job::Print {
                request,
                target,
                annotations,
            } => match if annotations
                .as_ref()
                .is_some_and(|s| s.has_visible_annotations())
            {
                self.document_with_annotations(annotations.as_ref())
                    .and_then(|stamped| {
                        let doc = stamped.as_ref().unwrap_or(&self.document);
                        doc.save_to_bytes().map_err(|e| e.to_string())
                    })
                    .and_then(|bytes| print::Session::begin_current(target, &self.info, bytes))
            } else if self.modified || annotations.is_some() {
                self.document
                    .save_to_bytes()
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| print::Session::begin_current(target, &self.info, bytes))
            } else {
                print::Session::begin(target, &self.info)
            } {
                Ok(session) => Active::Print { request, session },
                Err(error) => {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Print,
                        error,
                    });
                    return;
                }
            },
            Job::Save {
                request,
                dest,
                annotations,
            } => Active::Save {
                request,
                dest,
                annotations,
            },
            Job::Compact {
                request,
                dest,
                annotations,
            } => Active::Compact {
                request,
                dest,
                annotations,
            },
            Job::Extract {
                request,
                dest,
                pages,
                annotations,
            } => {
                if same_file(&dest, &self.info.path) {
                    (self.emit)(Event::JobFailed {
                        request,
                        kind: JobKind::Extract,
                        error: crate::i18n::pick(
                            "请选择其他路径，以免替换当前 PDF。",
                            "Please choose a different path to avoid replacing the current PDF.",
                        )
                        .into(),
                    });
                    return;
                }
                let valid = !pages.is_empty()
                    && pages.iter().all(|page| *page < page_count)
                    && pages.iter().copied().collect::<HashSet<_>>().len() == pages.len();
                let mut output = if valid {
                    self.pdfium
                        .create_new_pdf()
                        .map_err(|error| match crate::i18n::current() {
                            crate::i18n::Language::Zh => format!("无法创建提取的 PDF：{error}"),
                            crate::i18n::Language::En => {
                                format!("Could not create extracted PDF: {error}")
                            }
                        })
                } else {
                    Err(crate::i18n::pick(
                        "所选页面已失效。",
                        "Selected pages are no longer valid.",
                    )
                    .into())
                };

                if let Ok(document) = &mut output {
                    let range = pages
                        .iter()
                        .map(|page| (page + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                    if let Err(error) =
                        document
                            .pages_mut()
                            .copy_pages_from_document(&self.document, &range, 0)
                    {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Extract,
                            error: match crate::i18n::current() {
                                crate::i18n::Language::Zh => format!("无法复制所选页面：{error}"),
                                crate::i18n::Language::En => {
                                    format!("Could not copy selected pages: {error}")
                                }
                            },
                        });
                        return;
                    }
                    if let Some(snapshot) = annotations.filter(|s| s.has_any_annotations()) {
                        let mut extracted_pages = std::collections::HashMap::new();
                        for (new_slot, &old_slot) in pages.iter().enumerate() {
                            if let Some(list) = snapshot.pages.get(&old_slot)
                                && !list.is_empty()
                            {
                                extracted_pages.insert(new_slot as u32, list.clone());
                            }
                        }
                        if !extracted_pages.is_empty() {
                            let extracted_snapshot =
                                crate::annotation::rasterize::AnnotationExportSnapshot {
                                    visible: snapshot.visible,
                                    pages: extracted_pages,
                                };
                            if let Err(error) =
                                crate::annotation::pdf_sync::apply_annotations_to_document(
                                    document,
                                    &extracted_snapshot,
                                    crate::annotation::rasterize::STAMP_DPI,
                                )
                            {
                                (self.emit)(Event::JobFailed {
                                    request,
                                    kind: JobKind::Extract,
                                    error,
                                });
                                return;
                            }
                        }
                    }
                }

                match output {
                    Ok(output) => {
                        let total = pages.len() as u32;
                        (self.emit)(Event::Progress {
                            request,
                            kind: JobKind::Extract,
                            done: total,
                            total,
                        });
                        Active::Extract {
                            request,
                            dest,
                            total,
                            output,
                        }
                    }
                    Err(error) => {
                        (self.emit)(Event::JobFailed {
                            request,
                            kind: JobKind::Extract,
                            error,
                        });
                        return;
                    }
                }
            }
        });
    }

    /// Appends one page's worth of selected text.
    fn copy_step(&mut self) {
        let Some(mut copy) = self.copy.take() else {
            return;
        };

        let CopyRequest {
            from,
            to,
            granularity,
        } = copy.request;
        let last = (self.info.pages.len() as u32).saturating_sub(1);

        if copy.page > to.page.min(last) || self.info.pages.is_empty() {
            (self.emit)(Event::Copied(
                copy.out.trim_end_matches(['\n', ' ']).to_owned(),
            ));
            return;
        }

        let page = copy.page;

        if let Some(text) = self
            .with_passing_page(page, |page| extract(page, false))
            .flatten()
        {
            let range = text::selected_range(&text, page, &from, &to, granularity);
            let piece = text.text(range);

            if !copy.out.is_empty() && !copy.out.ends_with('\n') && !piece.is_empty() {
                copy.out.push('\n');
            }
            copy.out.push_str(&piece);
        }

        copy.page += 1;
        self.copy = Some(copy);
    }

    /// Searches on: past the pages known not to hold the query, which cost
    /// next to nothing, and through one that might.
    fn search_step(&mut self) {
        let Some(mut search) = self.search.take() else {
            return;
        };

        let pages = self.info.pages.len() as u32;

        // Bounded, so that a long run of misses cannot hold up a tile.
        for _ in 0..SEARCH_STRIDE {
            let ruled_out = search.done < pages
                && self.haystacks[((search.from + search.done) % pages) as usize]
                    .as_ref()
                    .is_some_and(|haystack| !haystack.contains(&search.needle));

            if !ruled_out {
                break;
            }

            search.done += 1;
        }

        if search.done >= pages || search.found >= MATCH_LIMIT {
            (self.emit)(Event::SearchDone {
                doc: self.info.id,
                search: search.id,
                capped: search.found >= MATCH_LIMIT,
            });
            return;
        }

        let index = (search.from + search.done) % pages;

        // Still to be ruled out; the next step takes it from there.
        if self.haystacks[index as usize]
            .as_ref()
            .is_some_and(|haystack| !haystack.contains(&search.needle))
        {
            self.search = Some(search);
            return;
        }

        let text = self
            .with_passing_page(index, |page| extract(page, false))
            .flatten();

        if let Some(text) = text {
            self.remember(index, &text);

            let matches: Vec<Match> = text
                .find(&search.needle)
                .into_iter()
                .map(|range| Match {
                    page: index,
                    start: range.start,
                    rects: text.rects(range),
                })
                .filter(|found| !found.rects.is_empty())
                .take(MATCH_LIMIT - search.found)
                .collect();

            if !matches.is_empty() {
                search.found += matches.len();

                (self.emit)(Event::Matches {
                    doc: self.info.id,
                    search: search.id,
                    matches,
                });
            }
        }

        search.done += 1;
        self.search = Some(search);
    }

    /// Advances the active job by one page.
    fn step(&mut self) {
        let Some(job) = self.job.take() else {
            return;
        };

        let kind = job.kind();
        let request = match &job {
            Active::Raster { request, .. }
            | Active::Estimate { request, .. }
            | Active::Export { request, .. }
            | Active::Print { request, .. }
            | Active::Save { request, .. }
            | Active::Extract { request, .. }
            | Active::Compact { request, .. } => *request,
        };
        let page_count = self.info.pages.len() as u32;

        let outcome: Result<Option<Active>, String> = match job {
            Active::Raster {
                request,
                dest,
                settings,
                pages,
                done,
                mut output,
                annotations,
            } => (|| {
                if let Some(&page) = pages.get(done) {
                    let size = self.info.pages[page as usize];
                    let stem = self
                        .info
                        .path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let mut image = raster::render(&self.document, page, size, settings)?;
                    if let Some(anns) = annotations.as_ref().and_then(|s| s.page_visible(page)) {
                        crate::annotation::rasterize::composite_annotations_onto_rgb(
                            &mut image,
                            anns,
                            iced::Size::new(size.width, size.height),
                        );
                    }
                    output.add(&stem, page, page_count, size, &image, settings)?;
                    let total = pages.len() as u32;
                    (self.emit)(Event::Progress {
                        request,
                        kind,
                        done: (done + 1) as u32,
                        total,
                    });
                    Ok(Some(Active::Raster {
                        request,
                        dest,
                        settings,
                        pages,
                        done: done + 1,
                        output,
                        annotations,
                    }))
                } else {
                    match &mut output {
                        raster::Output::Pdf(document) => atomic_save(document, &dest)?,
                        raster::Output::Images(_) => output.publish_images(&dest)?,
                    }
                    (self.emit)(Event::Exported {
                        request,
                        path: dest,
                    });
                    Ok(None)
                }
            })(),
            Active::Estimate {
                request,
                settings,
                samples,
                done,
                bytes,
                area,
            } => {
                let estimate = (|| {
                    if done < samples.len() {
                        let page = samples[done];
                        let size = self.info.pages[page as usize];
                        let image = raster::render(&self.document, page, size, settings)?;
                        let length = raster::jpeg(&image, settings.quality)?.len() as u64;
                        Ok(Some(Active::Estimate {
                            request,
                            settings,
                            samples,
                            done: done + 1,
                            bytes: bytes + length,
                            area: area + f64::from(size.width) * f64::from(size.height),
                        }))
                    } else {
                        let total_area: f64 = self
                            .info
                            .pages
                            .iter()
                            .map(|p| f64::from(p.width) * f64::from(p.height))
                            .sum();
                        let estimated = (bytes as f64 * total_area / area.max(1.0)) as u64
                            + u64::from(page_count) * 1024
                            + 4096;
                        (self.emit)(Event::RasterEstimated {
                            doc: self.info.id,
                            request,
                            bytes: Ok(estimated),
                        });
                        Ok(None)
                    }
                })();
                match estimate {
                    Ok(next) => Ok(next),
                    Err(error) => {
                        (self.emit)(Event::RasterEstimated {
                            doc: self.info.id,
                            request,
                            bytes: Err(error),
                        });
                        Ok(None)
                    }
                }
            }
            Active::Export {
                request,
                dest,
                targets,
                done,
                mut pages,
            } => {
                if let Some(&page) = targets.get(done) {
                    let size = self.size(page).unwrap_or(PageSize {
                        width: 612.0,
                        height: 792.0,
                    });
                    let (text, rules) = self
                        .with_passing_page(page, |page| {
                            (extract(page, true).unwrap_or_default(), rules(page))
                        })
                        .unwrap_or_default();

                    pages.push(markdown::Page::new(&text, size, rules));

                    let total = targets.len() as u32;
                    (self.emit)(Event::Progress {
                        request,
                        kind,
                        done: (done + 1) as u32,
                        total,
                    });

                    Ok(Some(Active::Export {
                        request,
                        dest,
                        targets,
                        done: done + 1,
                        pages,
                    }))
                } else {
                    let is_full_order = targets.len() == page_count as usize
                        && targets
                            .iter()
                            .enumerate()
                            .all(|(index, &page)| page == index as u32);
                    let output = if is_full_order {
                        markdown::render(&pages, &self.info.outline)
                    } else {
                        let remapped = remap_outline(&self.info.outline, &targets);
                        markdown::render(&pages, &remapped)
                    };

                    match atomic_write(&dest, output.as_bytes()) {
                        Ok(()) => {
                            (self.emit)(Event::Exported {
                                request,
                                path: dest,
                            });
                            Ok(None)
                        }
                        Err(error) => Err(error.to_string()),
                    }
                }
            }
            Active::Print {
                request,
                mut session,
            } => match session.step() {
                Ok(Some((done, total))) => {
                    (self.emit)(Event::Progress {
                        request,
                        kind,
                        done,
                        total,
                    });
                    Ok(Some(Active::Print { request, session }))
                }
                Ok(None) => {
                    (self.emit)(Event::Printed { request });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
            Active::Save {
                request,
                dest,
                annotations,
            } => match self.save_current(dest.clone(), annotations) {
                Ok(info) => {
                    (self.emit)(Event::Saved {
                        request,
                        info,
                        path: dest,
                    });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
            Active::Compact {
                request,
                dest,
                annotations,
            } => (|| {
                if crate::formats::is_image(&self.info.path)
                    && (!crate::formats::is_pdf(&dest) || same_file(&dest, &self.info.path))
                {
                    return Err(
                        crate::i18n::pick("请选择新的 PDF 文件", "Choose a new PDF file").into(),
                    );
                }
                let before = fs::metadata(&self.info.path)
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                let stamped = self.document_with_annotations(annotations.as_ref())?;
                let doc_to_save = stamped.as_ref().unwrap_or(&self.document);
                let temp = stage_save(doc_to_save, &dest)?;
                drop(stamped);
                let after = fs::metadata(&temp).map(|meta| meta.len()).unwrap_or(0);
                let same_path = same_file(&dest, &self.info.path);
                let replaced = !same_path || after < before;

                if same_path && after >= before {
                    let _ = fs::remove_file(&temp);
                } else if same_path {
                    self.replace_document(&temp, &dest)?;
                    let info = Arc::new(self.saved_info(&dest));
                    self.source_outline = info.outline.clone();
                    self.source_title = info.title.clone();
                    self.info = info.clone();
                    self.source_baseline = None;
                    self.modified = false;
                    (self.emit)(Event::Saved {
                        request,
                        info,
                        path: dest.clone(),
                    });
                } else {
                    publish_save(&temp, &dest).inspect_err(|_| {
                        let _ = fs::remove_file(&temp);
                    })?;
                }

                (self.emit)(Event::Compacted {
                    request,
                    path: dest,
                    before,
                    after,
                    replaced,
                });
                Ok(None)
            })(),
            Active::Extract {
                request,
                dest,
                total,
                output,
            } => match atomic_save(&output, &dest) {
                Ok(()) => {
                    (self.emit)(Event::Extracted {
                        request,
                        path: dest,
                        pages: total,
                    });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
        };

        match outcome {
            Ok(next) => self.job = next,
            Err(error) => (self.emit)(Event::JobFailed {
                request,
                kind,
                error,
            }),
        }
    }
}

fn rotate(original: PdfPageRenderRotation, quarter_turns: u8) -> PdfPageRenderRotation {
    let turns = match original {
        PdfPageRenderRotation::None => 0,
        PdfPageRenderRotation::Degrees90 => 1,
        PdfPageRenderRotation::Degrees180 => 2,
        PdfPageRenderRotation::Degrees270 => 3,
    };

    match (turns + quarter_turns) % 4 {
        0 => PdfPageRenderRotation::None,
        1 => PdfPageRenderRotation::Degrees90,
        2 => PdfPageRenderRotation::Degrees180,
        _ => PdfPageRenderRotation::Degrees270,
    }
}

fn remap_outline(outline: &[OutlineItem], sources: &[u32]) -> Vec<OutlineItem> {
    outline
        .iter()
        .filter_map(|item| {
            let page = item.page.and_then(|source| {
                sources
                    .iter()
                    .position(|candidate| *candidate == source)
                    .map(|slot| slot as u32)
            });
            (item.page.is_none() || page.is_some()).then(|| OutlineItem {
                title: item.title.clone(),
                depth: item.depth,
                page,
            })
        })
        .collect()
}

fn temporary_path(dest: &Path, sequence: &AtomicU64) -> PathBuf {
    let parent = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".into());
    parent.join(format!(
        ".{name}.folio-flow-{}-{}.tmp",
        std::process::id(),
        sequence.fetch_add(1, Ordering::Relaxed)
    ))
}

fn create_temporary(
    dest: &Path,
    sequence: &AtomicU64,
) -> std::io::Result<(std::fs::File, PathBuf)> {
    for _ in 0..32 {
        let path = temporary_path(dest, sequence);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        crate::i18n::pick(
            "临时文件路径持续被占用",
            "Temporary file path remained in use",
        ),
    ))
}

fn same_file(left: &Path, right: &Path) -> bool {
    left == right
        || fs::canonicalize(left)
            .ok()
            .zip(fs::canonicalize(right).ok())
            .is_some_and(|(left, right)| left == right)
}

fn stage_save(document: &PdfDocument, dest: &Path) -> Result<PathBuf, String> {
    let (mut file, temp) =
        create_temporary(dest, &TEMP_SEQUENCE).map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法创建临时 PDF：{error}"),
            crate::i18n::Language::En => format!("Could not create temporary PDF: {error}"),
        })?;

    let saved = (|| {
        document
            .save_to_writer(&mut file)
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法写入 PDF：{error}"),
                crate::i18n::Language::En => format!("Could not write PDF: {error}"),
            })?;
        file.flush().map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("无法刷新 PDF 文件：{error}"),
            crate::i18n::Language::En => format!("Could not flush PDF file: {error}"),
        })?;
        file.sync_all()
            .map_err(|error| match crate::i18n::current() {
                crate::i18n::Language::Zh => format!("无法同步 PDF 文件：{error}"),
                crate::i18n::Language::En => format!("Could not sync PDF file: {error}"),
            })
    })();

    if saved.is_err() {
        drop(file);
        let _ = fs::remove_file(&temp);
    }

    saved.map(|()| temp)
}

fn publish_save(temp: &Path, dest: &Path) -> Result<(), String> {
    fs::rename(temp, dest).map_err(|error| match crate::i18n::current() {
        crate::i18n::Language::Zh => format!("无法替换 {}：{error}", dest.display()),
        crate::i18n::Language::En => format!("Could not replace {}: {error}", dest.display()),
    })
}

fn atomic_save(document: &PdfDocument, dest: &Path) -> Result<(), String> {
    let temp = stage_save(document, dest)?;
    publish_save(&temp, dest).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

fn atomic_write(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let (mut file, temp) = create_temporary(dest, &TEMP_SEQUENCE)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

struct Region {
    page_width: u32,
    page_height: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Renders a region of a page straight into a buffer we own, so the pixels
/// travel to the GPU without an intermediate copy.
fn render(page: &PdfPage, region: Region, lcd_text: bool) -> Option<Bitmap> {
    let mut rgba = vec![0xff_u8; region.width as usize * region.height as usize * 4];

    {
        let mut bitmap = PdfBitmap::from_bytes(
            region.width as Pixels,
            region.height as Pixels,
            PdfBitmapFormat::BGRA,
            &mut rgba,
        )
        .ok()?;

        let config = PdfRenderConfig::new()
            .set_fixed_size(region.page_width as Pixels, region.page_height as Pixels)
            .set_origin(-(region.x as Pixels), -(region.y as Pixels))
            // The buffer starts out opaque white already.
            .clear_before_rendering(false)
            .set_reverse_byte_order(true)
            .use_lcd_text_rendering(lcd_text)
            .render_annotations(true);

        page.render_into_bitmap_with_config(&mut bitmap, &config)
            .ok()?;
    }

    Some(Bitmap {
        width: region.width,
        height: region.height,
        rgba,
    })
}

/// Extracts a `[x..x+width, y..y+height]` sub-rectangle from a whole-page RGBA
/// bitmap via contiguous row copies.
fn slice_bitmap(src: &Bitmap, x: u32, y: u32, width: u32, height: u32) -> Bitmap {
    let src_stride = src.width as usize * 4;
    let dst_stride = width as usize * 4;
    let x_bytes = x as usize * 4;
    let mut rgba = vec![0xff_u8; dst_stride * height as usize];
    for row in 0..height as usize {
        let src_start = (y as usize + row) * src_stride + x_bytes;
        let dst_start = row * dst_stride;
        rgba[dst_start..dst_start + dst_stride]
            .copy_from_slice(&src.rgba[src_start..src_start + dst_stride]);
    }
    Bitmap {
        width,
        height,
        rgba,
    }
}

/// Downsamples a whole-page RGBA bitmap to `(dst_w, dst_h)` using a fast
/// area-averaging box filter for crisp sidebar thumbnails without re-rendering
/// through PDFium.
fn downsample_bitmap(src: &Bitmap, dst_w: u32, dst_h: u32) -> Bitmap {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    let src_w = src.width.max(1) as usize;
    let src_h = src.height.max(1) as usize;
    let mut rgba = vec![0xff_u8; dst_w as usize * dst_h as usize * 4];

    for dy in 0..dst_h as usize {
        let sy0 = dy * src_h / dst_h as usize;
        let sy1 = (((dy + 1) * src_h) / dst_h as usize)
            .max(sy0 + 1)
            .min(src_h);
        for dx in 0..dst_w as usize {
            let sx0 = dx * src_w / dst_w as usize;
            let sx1 = (((dx + 1) * src_w) / dst_w as usize)
                .max(sx0 + 1)
                .min(src_w);
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut a = 0u32;
            let mut count = 0u32;
            for sy in sy0..sy1 {
                let row_off = sy * src_w * 4;
                for sx in sx0..sx1 {
                    let off = row_off + sx * 4;
                    r += src.rgba[off] as u32;
                    g += src.rgba[off + 1] as u32;
                    b += src.rgba[off + 2] as u32;
                    a += src.rgba[off + 3] as u32;
                    count += 1;
                }
            }
            let dst_off = (dy * dst_w as usize + dx) * 4;
            let denom = count.max(1);
            rgba[dst_off] = (r / denom) as u8;
            rgba[dst_off + 1] = (g / denom) as u8;
            rgba[dst_off + 2] = (b / denom) as u8;
            rgba[dst_off + 3] = (a / denom) as u8;
        }
    }

    Bitmap {
        width: dst_w,
        height: dst_h,
        rgba,
    }
}

/// Maps PDF page space (origin bottom-left, unrotated, possibly offset by the
/// crop box) to view space (origin top-left, rotated as displayed).
struct ViewMap {
    origin: (f32, f32),
    x_axis: (f32, f32),
    y_axis: (f32, f32),
}

impl ViewMap {
    fn new(page: &PdfPage) -> Self {
        // Probe PDFium's own transform at a high scale and recover the
        // affine map from three points. Page rotation is always a multiple
        // of 90°, so the axes can be snapped to exact unit vectors.
        const SCALE: f32 = 64.0;
        const SPAN: f32 = 1024.0;

        let config = PdfRenderConfig::new().scale_page_by_factor(SCALE);
        let probe = |x: f32, y: f32| {
            page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config)
                .map(|(x, y)| (x as f32 / SCALE, y as f32 / SCALE))
        };

        match (probe(0.0, 0.0), probe(SPAN, 0.0), probe(0.0, SPAN)) {
            (Ok(origin), Ok(x), Ok(y)) => Self {
                origin,
                x_axis: (
                    ((x.0 - origin.0) / SPAN).round(),
                    ((x.1 - origin.1) / SPAN).round(),
                ),
                y_axis: (
                    ((y.0 - origin.0) / SPAN).round(),
                    ((y.1 - origin.1) / SPAN).round(),
                ),
            },
            _ => Self {
                origin: (0.0, page.height().value),
                x_axis: (1.0, 0.0),
                y_axis: (0.0, -1.0),
            },
        }
    }

    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.origin.0 + self.x_axis.0 * x + self.y_axis.0 * y,
            self.origin.1 + self.x_axis.1 * x + self.y_axis.1 * y,
        )
    }

    /// Whether text running at `angle` in page space ends up anything other
    /// than left-to-right on screen.
    fn is_rotated(&self, angle: f32) -> bool {
        let (sin, cos) = angle.sin_cos();
        let across = self.x_axis.0 * cos + self.y_axis.0 * sin;
        let down = self.x_axis.1 * cos + self.y_axis.1 * sin;

        down.abs() > 0.2 || across < 0.0
    }

    fn rect(&self, rect: &PdfRect) -> Rect {
        let a = self.point(rect.left().value, rect.bottom().value);
        let b = self.point(rect.right().value, rect.top().value);

        Rect {
            x0: a.0.min(b.0),
            y0: a.1.min(b.1),
            x1: a.0.max(b.0),
            y1: a.1.max(b.1),
        }
    }
}

/// Paths with more segments than this are artwork, not ruling.
const RULE_PATH_SEGMENTS: usize = 4_000;
/// Upper bound on segments examined per page, so a page of dense vector art
/// cannot stall an export.
const RULE_PAGE_SEGMENTS: usize = 40_000;
/// Anything at most this thick is a line, however it was painted.
const RULE_THICKNESS: f32 = 3.0;
const RULE_MIN_LENGTH: f32 = 6.0;

/// Collects the straight horizontal and vertical lines drawn on a page, in
/// view space. These are what tables are recognised by.
fn rules(page: &PdfPage) -> Vec<Rule> {
    let map = ViewMap::new(page);
    let mut out = Vec::new();
    let mut budget = RULE_PAGE_SEGMENTS;

    collect_rules(page.objects().iter(), &[], &map, &mut budget, &mut out);
    out
}

fn collect_rules<'a>(
    objects: impl Iterator<Item = PdfPageObject<'a>>,
    // Matrices of the enclosing form objects, innermost first.
    forms: &[PdfMatrix],
    map: &ViewMap,
    budget: &mut usize,
    out: &mut Vec<Rule>,
) {
    for object in objects {
        if let Some(form) = object.as_x_object_form_object() {
            if forms.len() < 4
                && let Ok(matrix) = form.matrix()
            {
                let mut nested = vec![matrix];
                nested.extend_from_slice(forms);
                collect_rules(form.iter(), &nested, map, budget, out);
            }
            continue;
        }

        let Some(path) = object.as_path_object() else {
            continue;
        };

        let segments = path.segments();
        let count = segments.len() as usize;

        if !(2..=RULE_PATH_SEGMENTS).contains(&count) || count > *budget {
            continue;
        }

        *budget -= count;

        let Ok(own) = path.matrix() else {
            continue;
        };

        // Path coordinates are local: apply the path's matrix, then each
        // enclosing form's, then the page's own transform.
        let place = |x: PdfPoints, y: PdfPoints| {
            let mut point = own.apply_to_points(x, y);

            for form in forms {
                point = form.apply_to_points(point.0, point.1);
            }

            map.point(point.0.value, point.1.value)
        };

        let mut edges: Vec<((f32, f32), (f32, f32))> = Vec::new();
        let mut start = (0.0, 0.0);
        let mut current = (0.0, 0.0);
        let mut bounds = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        let mut curved = false;

        for segment in segments.iter() {
            let point = place(segment.x(), segment.y());

            bounds = (
                bounds.0.min(point.0),
                bounds.1.min(point.1),
                bounds.2.max(point.0),
                bounds.3.max(point.1),
            );

            match segment.segment_type() {
                PdfPathSegmentType::MoveTo => start = point,
                PdfPathSegmentType::LineTo => edges.push((current, point)),
                _ => curved = true,
            }

            current = point;

            if segment.is_close() {
                edges.push((current, start));
                current = start;
            }
        }

        let (width, height) = (bounds.2 - bounds.0, bounds.3 - bounds.1);

        // A sliver, stroked or filled, is a single rule along its length.
        if width.min(height) <= RULE_THICKNESS {
            if !curved && width.max(height) >= RULE_MIN_LENGTH {
                out.push(if width >= height {
                    Rule {
                        horizontal: true,
                        at: (bounds.1 + bounds.3) * 0.5,
                        from: bounds.0,
                        to: bounds.2,
                    }
                } else {
                    Rule {
                        horizontal: false,
                        at: (bounds.0 + bounds.2) * 0.5,
                        from: bounds.1,
                        to: bounds.3,
                    }
                });
            }
            continue;
        }

        // Otherwise only outlines count: the edges of a stroked box or of a
        // whole grid drawn as one path. A filled area is a background.
        if !path.is_stroked().unwrap_or(false) {
            continue;
        }

        let straight: Vec<Rule> = edges
            .iter()
            .filter_map(|(a, b)| {
                let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());

                if dy <= 0.7 && dx >= RULE_MIN_LENGTH {
                    Some(Rule {
                        horizontal: true,
                        at: (a.1 + b.1) * 0.5,
                        from: a.0.min(b.0),
                        to: a.0.max(b.0),
                    })
                } else if dx <= 0.7 && dy >= RULE_MIN_LENGTH {
                    Some(Rule {
                        horizontal: false,
                        at: (a.0 + b.0) * 0.5,
                        from: a.1.min(b.1),
                        to: a.1.max(b.1),
                    })
                } else {
                    None
                }
            })
            .collect();

        // A box with rounded corners: its four sides stop short of one
        // another, so give the frame its full extent or they would read as
        // unrelated rules.
        let sides = edges
            .iter()
            .filter(|(a, b)| (b.0 - a.0).abs().max((b.1 - a.1).abs()) > 0.5)
            .count();

        if curved && straight.len() == 4 && sides == 4 {
            for (horizontal, at) in [
                (true, bounds.1),
                (true, bounds.3),
                (false, bounds.0),
                (false, bounds.2),
            ] {
                out.push(Rule {
                    horizontal,
                    at,
                    from: if horizontal { bounds.0 } else { bounds.1 },
                    to: if horizontal { bounds.2 } else { bounds.3 },
                });
            }
        } else {
            out.extend(straight);
        }
    }
}

/// Reads the text layer. `styled` additionally resolves font size and style
/// per glyph, which costs extra library calls and is only needed for export.
fn extract(page: &PdfPage, styled: bool) -> Option<PageText> {
    let map = ViewMap::new(page);
    let text = page.text().ok()?;
    let chars = text.chars();
    let mut glyphs = Vec::with_capacity(chars.len());
    let mut fonts = Fonts::default();
    // Which font each glyph uses, parallel to `glyphs`.
    let mut glyph_fonts: Vec<usize> = Vec::new();

    for char in chars.iter() {
        let ch = match char.unicode_char() {
            Some('\r') | None => continue,
            Some('\n') => '\n',
            // PDFium reports a hyphen that breaks a word across lines as U+0002.
            Some('\u{2}') => '-',
            Some('\u{a0}') => ' ',
            Some(ch) if ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') => continue,
            Some(ch) => ch,
        };

        let rect = if ch.is_whitespace() {
            Rect::default()
        } else {
            char.loose_bounds()
                .or_else(|_| char.tight_bounds())
                .map(|bounds| map.rect(&bounds))
                .unwrap_or_default()
        };

        let mut glyph = Glyph {
            ch,
            rect,
            size: 0.0,
            style: 0,
        };

        if styled {
            let mut font = usize::MAX;

            if !rect.is_empty() {
                glyph.size = char.scaled_font_size().value;
                font = fonts.intern(&char);
                glyph.style = fonts.entries[font].style;
                fonts.entries[font].observe(ch, rect.width() / glyph.size.max(0.1));

                if map.is_rotated(char.angle_radians().unwrap_or(0.0)) {
                    glyph.style |= markdown::ROTATED;
                }
            }

            glyph_fonts.push(font);
        }

        glyphs.push(glyph);
    }

    // Judged once per font, not once per glyph: it sorts every advance the
    // font was seen at.
    let monospaced: Vec<bool> = fonts.entries.iter().map(Font::is_monospaced).collect();

    for (glyph, font) in glyphs.iter_mut().zip(&glyph_fonts) {
        if monospaced.get(*font).copied().unwrap_or(false) {
            glyph.style |= text::MONO;
        }
    }

    Some(PageText::new(glyphs))
}

/// Reads the links a page marks, in the order PDFium paints its annotations.
/// `pages` is the document's, for placing where each link leads.
fn links(page: &PdfPage, pages: &[PageSize]) -> Vec<Link> {
    let annotations = page.annotations();
    let mut map = None;
    let mut links = Vec::new();

    // By place among the annotations of every kind: the library's own list
    // of links counts the same way, and so repeats a link once for every
    // other annotation ahead of it.
    for index in 0..annotations.len() {
        if links.len() >= LINK_LIMIT {
            break;
        }

        let Ok(annotation) = annotations.get(index) else {
            continue;
        };
        let Some(link) = annotation
            .as_link_annotation()
            .and_then(|annotation| annotation.link().ok())
        else {
            continue;
        };
        let Some(target) = target(&link, pages) else {
            continue;
        };
        let Ok(bounds) = annotation.bounds() else {
            continue;
        };

        let rect = map.get_or_insert_with(|| ViewMap::new(page)).rect(&bounds);

        if !rect.is_empty() {
            links.push(Link { rect, target });
        }
    }

    links.shrink_to_fit();
    links
}

/// Where a link leads, if it is somewhere a reader may be taken: a place in
/// this document or an address. A link that would run a program or open
/// another file leads nowhere.
fn target(link: &PdfLink, pages: &[PageSize]) -> Option<Target> {
    let destination = match link.action() {
        // A destination named outright, without an action.
        None => link.destination(),
        Some(action) => match action.action_type() {
            PdfActionType::GoToDestinationInSameDocument => link.destination(),
            PdfActionType::Uri => {
                let uri = match action.as_uri_action()?.uri() {
                    Ok(uri) => uri,
                    // Not UTF-8: an address with a letter outside ASCII,
                    // from a producer that writes one byte to the letter.
                    Err(PdfiumError::CStringConversionError(error)) => error
                        .into_cstring()
                        .as_bytes()
                        .iter()
                        .map(|byte| char::from(*byte))
                        .collect(),
                    Err(_) => return None,
                };

                return (!uri.is_empty() && uri.len() <= URI_LIMIT)
                    .then(|| Target::Uri(uri.into_boxed_str()));
            }
            // PDFium reads a destination out of these too, but the page it
            // names is one of another document.
            _ => None,
        },
    }?;

    let page = u32::try_from(destination.page_index().ok()?).ok()?;
    let size = pages.get(page as usize)?;

    let top = match destination.view_settings().ok()? {
        PdfDestinationViewSettings::SpecificCoordinatesAndZoom(_, top, _)
        | PdfDestinationViewSettings::FitPageHorizontallyToWindow(top)
        | PdfDestinationViewSettings::FitBoundsHorizontallyToWindow(top) => {
            top.map(|top| top.value)
        }
        PdfDestinationViewSettings::FitPageToRectangle(rect) => Some(rect.top().value),
        _ => None,
    };

    Some(Target::Page {
        page,
        // Measured up from the foot of the page, which is right unless that
        // page is rotated or cropped; finding out would mean parsing it.
        top: top.map(|top| (size.height - top).clamp(0.0, size.height)),
    })
}

/// Per-page font table. Style is a property of the font, so it is resolved
/// once per font rather than once per glyph.
#[derive(Default)]
struct Fonts {
    entries: Vec<Font>,
}

struct Font {
    name: String,
    style: u8,
    /// Advance of each glyph seen, in ems.
    advances: Vec<f32>,
    /// Whether letters that differ in width in any proportional design have
    /// both been seen: without them, equal advances prove nothing (digits
    /// alone are the same width in most fonts).
    saw_narrow: bool,
    saw_wide: bool,
}

impl Font {
    fn observe(&mut self, ch: char, advance: f32) {
        if advance > 0.05 {
            self.advances.push(advance);
            self.saw_narrow |= matches!(
                ch,
                'i' | 'l' | 'I' | 'j' | 't' | 'f' | '.' | ',' | ':' | ';' | '\'' | '!' | '|'
            );
            self.saw_wide |= matches!(
                ch,
                'm' | 'w' | 'M' | 'W' | '@' | 'G' | 'O' | 'D' | 'H' | 'N'
            );
        }
    }

    /// Many embedded fonts do not declare themselves fixed pitch; uniform
    /// advances give them away. Nearly uniform is enough: a fixed-pitch
    /// font may still carry the odd wide glyph.
    fn is_monospaced(&self) -> bool {
        if self.style & text::MONO != 0 {
            return true;
        }

        if self.advances.len() < 12 || !self.saw_narrow || !self.saw_wide {
            return false;
        }

        let mut sorted = self.advances.clone();
        sorted.sort_by(f32::total_cmp);

        let median = sorted[sorted.len() / 2];
        let typical = sorted
            .iter()
            .filter(|advance| (**advance - median).abs() <= median * 0.03)
            .count();

        typical * 100 >= sorted.len() * 96
    }
}

impl Fonts {
    fn intern(&mut self, char: &PdfPageTextChar) -> usize {
        let name = char.font_name();

        if let Some(index) = self.entries.iter().position(|font| font.name == name) {
            return index;
        }

        self.entries.push(Font {
            style: style_of(char, &name.to_ascii_lowercase()),
            name,
            advances: Vec::new(),
            saw_narrow: false,
            saw_wide: false,
        });

        self.entries.len() - 1
    }
}

fn style_of(char: &PdfPageTextChar, name: &str) -> u8 {
    let mut style = 0;

    let heavy = matches!(
        char.font_weight(),
        Some(
            PdfFontWeight::Weight600
                | PdfFontWeight::Weight700Bold
                | PdfFontWeight::Weight800
                | PdfFontWeight::Weight900
        )
    );

    if heavy
        || ["bold", "black", "heavy", "semibold", "demi"]
            .iter()
            .any(|hint| name.contains(hint))
    {
        style |= text::BOLD;
    }

    if char.font_is_italic() || name.contains("italic") || name.contains("oblique") {
        style |= text::ITALIC;
    }

    if char.font_is_fixed_pitch()
        || ["mono", "courier", "consolas", "menlo"]
            .iter()
            .any(|hint| name.contains(hint))
    {
        style |= text::MONO;
    }

    style
}

fn resolve_export_pages(pages: Option<Vec<u32>>, page_count: u32) -> Result<Vec<u32>, String> {
    if page_count == 0 {
        return Err(
            crate::i18n::pick("文档没有可导出的页面", "Document has no pages to export").into(),
        );
    }
    match pages {
        None => Ok((0..page_count).collect()),
        Some(list) => {
            let valid = !list.is_empty()
                && list.iter().all(|page| *page < page_count)
                && list.iter().copied().collect::<HashSet<_>>().len() == list.len();
            if valid {
                Ok(list)
            } else {
                Err(
                    crate::i18n::pick("选中的导出页面无效", "Invalid pages selected for export")
                        .into(),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_creation_retries_without_deleting_a_collision() {
        static SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "folio-temporary-collision-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let dest = root.join("output.md");
        let collision = temporary_path(&dest, &SEQUENCE);
        std::fs::write(&collision, b"keep").unwrap();

        let (mut owned, path) = create_temporary(&dest, &SEQUENCE).unwrap();
        assert_ne!(path, collision);
        owned.write_all(b"owned").unwrap();
        drop(owned);

        assert_eq!(std::fs::read(&collision).unwrap(), b"keep");
        assert_eq!(std::fs::read(&path).unwrap(), b"owned");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn atomic_write_replaces_output_and_cleans_up_failed_staging() {
        static SEQUENCE: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "folio-atomic-write-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let dest = root.join("output.md");
        atomic_write(&dest, b"old").unwrap();
        atomic_write(&dest, b"new").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");

        let blocked = root.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        assert!(atomic_write(&blocked, b"cannot replace a directory").is_err());
        assert!(blocked.is_dir());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        assert!(same_file(&root, &root.join(".")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn view_map_matches_known_crop_rotation_and_mixed_page_geometry() {
        let _exclusive = exclusive();
        let pdfium = pdfium().as_ref().unwrap();
        let document = pdfium
            .load_pdf_from_file(&crate::engine::tests::geometry_fixture_path(), None)
            .unwrap();

        let sizes = document.pages().page_sizes().unwrap();
        assert_eq!(
            sizes
                .iter()
                .map(|size| (size.width().value, size.height().value))
                .collect::<Vec<_>>(),
            [
                (512.0, 672.0),
                (672.0, 512.0),
                (512.0, 672.0),
                (672.0, 512.0),
                (732.0, 532.0),
            ]
        );

        let expected = [
            (
                (-50.0, 732.0),
                (1.0, 0.0),
                (0.0, -1.0),
                (50.0, 582.0),
                (130.0, 522.0),
                Rect {
                    x0: 50.0,
                    y0: 522.0,
                    x1: 130.0,
                    y1: 582.0,
                },
            ),
            (
                (-60.0, -50.0),
                (0.0, 1.0),
                (1.0, 0.0),
                (90.0, 50.0),
                (150.0, 130.0),
                Rect {
                    x0: 90.0,
                    y0: 50.0,
                    x1: 150.0,
                    y1: 130.0,
                },
            ),
            (
                (562.0, -60.0),
                (-1.0, 0.0),
                (0.0, 1.0),
                (462.0, 90.0),
                (382.0, 150.0),
                Rect {
                    x0: 382.0,
                    y0: 90.0,
                    x1: 462.0,
                    y1: 150.0,
                },
            ),
            (
                (732.0, 562.0),
                (0.0, -1.0),
                (-1.0, 0.0),
                (582.0, 462.0),
                (522.0, 382.0),
                Rect {
                    x0: 522.0,
                    y0: 382.0,
                    x1: 582.0,
                    y1: 462.0,
                },
            ),
            (
                (-30.0, 572.0),
                (1.0, 0.0),
                (0.0, -1.0),
                (70.0, 422.0),
                (150.0, 362.0),
                Rect {
                    x0: 70.0,
                    y0: 362.0,
                    x1: 150.0,
                    y1: 422.0,
                },
            ),
        ];

        for (index, (origin, x_axis, y_axis, lower_left, upper_right, rect)) in
            expected.into_iter().enumerate()
        {
            let page = document.pages().get(index as i32).unwrap();
            let map = ViewMap::new(&page);
            assert_close(map.origin, origin);
            assert_close(map.x_axis, x_axis);
            assert_close(map.y_axis, y_axis);
            assert_close(map.point(100.0, 150.0), lower_left);
            assert_close(map.point(180.0, 210.0), upper_right);

            let source = PdfRect::new(
                PdfPoints::new(150.0),
                PdfPoints::new(100.0),
                PdfPoints::new(210.0),
                PdfPoints::new(180.0),
            );
            assert_close(
                (map.rect(&source).x0, map.rect(&source).y0),
                (rect.x0, rect.y0),
            );
            assert_close(
                (map.rect(&source).x1, map.rect(&source).y1),
                (rect.x1, rect.y1),
            );

            let display = map.point(123.25, 234.75);
            let delta = (display.0 - map.origin.0, display.1 - map.origin.1);
            let determinant = map.x_axis.0 * map.y_axis.1 - map.y_axis.0 * map.x_axis.1;
            let source_x = (delta.0 * map.y_axis.1 - delta.1 * map.y_axis.0) / determinant;
            let source_y = (map.x_axis.0 * delta.1 - map.x_axis.1 * delta.0) / determinant;
            assert_close((source_x, source_y), (123.25, 234.75));
        }

        fn assert_close(actual: (f32, f32), expected: (f32, f32)) {
            assert!(
                (actual.0 - expected.0).abs() < 0.01 && (actual.1 - expected.1).abs() < 0.01,
                "{actual:?} != {expected:?}"
            );
        }
    }

    #[test]
    fn recycling_an_edited_document_keeps_its_content_and_returns_to_idle() {
        let _exclusive = exclusive();
        let pdfium = pdfium().as_ref().unwrap();
        let path = crate::engine::tests::fixture_path();
        let source = pdfium.load_pdf_from_file(&path, None).unwrap();
        let expected = source.pages().get(2).unwrap().text().unwrap().all();
        let mut document = pdfium.create_new_pdf().unwrap();
        document
            .pages_mut()
            .copy_pages_from_document(&source, "3,1,2", 0)
            .unwrap();
        let info = Arc::new(describe(&document, 1, &path));
        let shared = Shared {
            queue: Mutex::new(super::super::Queue::default()),
            wake: std::sync::Condvar::new(),
            lcd_text: std::sync::atomic::AtomicBool::new(false),
        };
        let emit: Emit = Box::new(|_| {});
        let mut session = Session {
            pdfium,
            pages: VecDeque::new(),
            document,
            source_baseline: None,
            modified: true,
            parsed: RECYCLE_AFTER,
            scratch: None,
            haystacks: vec![None, None, None],
            source_outline: Vec::new(),
            source_title: String::new(),
            info,
            shared: &shared,
            emit: &emit,
            sent: VecDeque::new(),
            tiles_sent: 0,
            lcd_text: shared.lcd_text.load(Ordering::Relaxed),
            copy: None,
            search: None,
            job: None,
        };
        session.tidy();
        assert_eq!(session.parsed, 0);
        assert!(session.scratch.is_none());
        assert_eq!(
            session
                .document
                .pages()
                .get(0)
                .unwrap()
                .text()
                .unwrap()
                .all(),
            expected
        );
    }
}
