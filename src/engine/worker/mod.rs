//! Background PDFium worker thread and session scheduler.

mod document;
mod extract;
#[cfg(windows)]
pub(crate) mod impose;
mod jobs;
mod render;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use pdfium_render::prelude::*;

use crate::trace;

use super::text;
use super::{
    CopyRequest, DocInfo, EditRequest, Event, ImportRequest, Job, JobKind, Open, OutlineItem,
    PageSize, SearchRequest, Shared, TileKey, Wanted, markdown, page_pixels, raster,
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

pub(crate) fn exclusive() -> MutexGuard<'static, ()> {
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
            password,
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
                open_image(pdfium, &path).map_err(OpenError::Other)
            } else if crate::formats::is_word(&path) {
                open_docx(pdfium, &path).map_err(OpenError::Other)
            } else {
                {
                    #[cfg(test)]
                    shared.document_loads.fetch_add(1, Ordering::Relaxed);
                    pdfium.load_pdf_from_file(&path, password.as_deref())
                }
                .map_err(|e| {
                    if is_password_error(&e) {
                        OpenError::Password {
                            wrong_password: password.is_some(),
                        }
                    } else {
                        OpenError::Other(describe_open_error(&e))
                    }
                })
                .and_then(|doc| {
                    if password.is_some() {
                        unlocked_copy(pdfium, doc).map_err(OpenError::Other)
                    } else {
                        Ok((doc, None))
                    }
                })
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

        drop(password);
        let (info, document, source_baseline, loaded_annotations) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                match error {
                    OpenError::Password { wrong_password } => {
                        emit(Event::PasswordRequired {
                            request,
                            path,
                            wrong_password,
                        });
                    }
                    OpenError::Other(error) => {
                        emit(Event::OpenFailed {
                            request,
                            path,
                            error,
                        });
                    }
                }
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
                queue.page_copy = None;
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
            bookmark_sources: (0..info.pages.len() as u32).collect(),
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
        queue.page_copy = None;
        queue.jobs.clear();

        queue = shared.wake.wait(queue).ok()?;
    }
}

fn open_docx<'p>(
    pdfium: &'p Pdfium,
    path: &Path,
) -> Result<(PdfDocument<'p>, Option<PdfDocument<'p>>), String> {
    let pdf = super::docx::read_pdf_bytes(path)?;
    let source = pdfium
        .load_pdf_from_byte_vec(pdf, None)
        .map_err(|error| error.to_string())?;
    let bytes = source.save_to_bytes().map_err(|error| error.to_string())?;
    let document = pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .map_err(|error| error.to_string())?;
    Ok((document, Some(source)))
}

fn open_image<'p>(
    pdfium: &'p Pdfium,
    path: &Path,
) -> Result<(PdfDocument<'p>, Option<PdfDocument<'p>>), String> {
    let mut source = pdfium.create_new_pdf().map_err(|e| e.to_string())?;
    raster::append_image_file(&mut source, path)?;
    // Keep the original for undo, but avoid compressing and reloading a
    // complete PDF just to create the editable working copy.
    let mut document = pdfium.create_new_pdf().map_err(|e| e.to_string())?;
    document
        .pages_mut()
        .append(&source)
        .map_err(|e| e.to_string())?;
    Ok((document, Some(source)))
}

/// Create an independent, password-free working PDF and its baseline in memory.
fn unlocked_copy<'p>(
    pdfium: &'p Pdfium,
    encrypted: PdfDocument<'p>,
) -> Result<(PdfDocument<'p>, Option<PdfDocument<'p>>), String> {
    let bytes = encrypted
        .save_unencrypted_to_bytes()
        .map_err(|e| e.to_string())?;
    let baseline = pdfium
        .load_pdf_from_byte_vec(bytes.clone(), None)
        .map_err(|e| e.to_string())?;
    let working = pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .map_err(|e| e.to_string())?;
    Ok((working, Some(baseline)))
}

enum OpenError {
    Password { wrong_password: bool },
    Other(String),
}

fn is_password_error(error: &PdfiumError) -> bool {
    matches!(
        error,
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
    )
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
        hide_empty_leaf_outline(&mut outline);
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
            id: out.len() as u64,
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

fn hide_empty_leaf_outline(outline: &mut Vec<OutlineItem>) {
    let keep: Vec<bool> = outline
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.page.is_some()
                || outline
                    .get(index + 1)
                    .is_some_and(|next| next.depth > item.depth)
        })
        .collect();
    let mut index = 0;
    outline.retain(|_| {
        let keep_item = keep[index];
        index += 1;
        keep_item
    });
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
/// this threshold (e.g. high zoom), nearby tiles share a bounded subregion.
const WHOLE_PAGE_RENDER_MAX_PIXELS: u64 = 8_000_000;

/// A vertical scroll exposes a horizontal strip. On a wide screen, send
/// that strip through PDFium together instead of decoding the same page
/// three or four times across its width. When 9–12 columns are needed,
/// allow two consecutive rows per pass (at most ~24 MiB of temporary RGBA).
fn batch_grid(page_width: u32) -> (u16, u16) {
    let cols = page_width.div_ceil(super::TILE).clamp(4, 16) as u16;
    let rows = if (9..=12).contains(&cols) {
        2
    } else {
        16 / cols
    };
    (cols, rows)
}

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
    PageCopy(
        (
            u64,
            u64,
            Vec<u32>,
            Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        ),
    ),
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
    Save {
        request: u64,
        dest: PathBuf,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<super::BookmarkEdit>,
        bookmark_use_source: bool,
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
        smart: Option<(super::smart_compression::Preset, bool)>,
        annotations: Option<crate::annotation::rasterize::AnnotationExportSnapshot>,
        bookmarks: Vec<super::BookmarkEdit>,
        bookmark_use_source: bool,
    },
    SmartCompact {
        request: u64,
        dest: Option<PathBuf>,
        lossless_stage: Option<Arc<LosslessStage>>,
        before: u64,
        stamp: super::smart_compression::SourceStamp,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        handle: std::thread::JoinHandle<Result<Vec<u8>, String>>,
        progress: Arc<AtomicU64>,
        last_progress: u64,
        expected_outline: Option<Vec<OutlineItem>>,
    },
}

// Dropped even when the document closes while the compression thread is active.
struct LosslessStage(PathBuf);

impl Drop for LosslessStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Active<'_> {
    fn kind(&self) -> JobKind {
        match self {
            Active::Raster { .. } | Active::Estimate { .. } => JobKind::Raster,
            Active::Export { .. } => JobKind::Export,
            Active::Save { .. } => JobKind::Save,
            Active::Extract { .. } => JobKind::Extract,
            Active::Compact { .. } | Active::SmartCompact { .. } => JobKind::Compact,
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
    bookmark_sources: Vec<u32>,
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

                    // Ctrl+C has to finish before the next key, even while the
                    // visible page is still rendering tiles.
                    if let Some(copy) = queue.page_copy.take() {
                        break Task::PageCopy(copy);
                    }

                    if !queue.wanted.tiles.is_empty() {
                        let first = queue.wanted.tiles.remove(0);
                        let received = queue.wanted.received;
                        let mut keys = vec![first];
                        let mut also_thumbnail = false;

                        if let Some(size) = self.size(first.page) {
                            let (pw, ph) = page_pixels(size, first.scale());
                            let whole =
                                u64::from(pw) * u64::from(ph) <= WHOLE_PAGE_RENDER_MAX_PIXELS;
                            let (cols, rows) = batch_grid(pw);
                            queue.wanted.tiles.retain(|&candidate| {
                                let same_block = candidate.col / cols == first.col / cols
                                    && candidate.row / rows == first.row / rows;
                                if candidate.page == first.page
                                    && candidate.scale == first.scale
                                    && (whole || same_block)
                                {
                                    keys.push(candidate);
                                    false
                                } else {
                                    true
                                }
                            });
                            if whole
                                && let Some(pos) = queue
                                    .wanted
                                    .thumbnails
                                    .iter()
                                    .position(|&p| p == first.page)
                            {
                                queue.wanted.thumbnails.remove(pos);
                                also_thumbnail = true;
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

                    // A text copy is interactive, so it runs ahead of long jobs.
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

                    if let Some(Active::SmartCompact {
                        handle,
                        progress,
                        last_progress,
                        ..
                    }) = &self.job
                    {
                        if handle.is_finished()
                            || progress.load(Ordering::Relaxed) != *last_progress
                        {
                            break Task::Step;
                        }
                        // The independent Rust compression thread does not need
                        // PDFium. Keep other tabs and visible page rendering live.
                        if !queue.wanted.thumbnails.is_empty() {
                            break Task::Thumbnail(queue.wanted.thumbnails.remove(0));
                        }
                        let Ok((guard, _)) = self
                            .shared
                            .wake
                            .wait_timeout(queue, std::time::Duration::from_millis(50))
                        else {
                            return Exit::Shutdown;
                        };
                        queue = guard;
                        continue;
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

                    match text::Needle::new(&request.query) {
                        Some(needle) => {
                            self.search = Some(Search {
                                id: request.id,
                                needle,
                                from: request.from.min(last),
                                done: 0,
                                found: 0,
                            });
                        }
                        // Nothing survives folding (e.g. a lone combining
                        // mark): finish at once instead of leaving the find
                        // bar waiting for a SearchDone that never comes.
                        None => {
                            (self.emit)(Event::SearchDone {
                                doc: self.info.id,
                                search: request.id,
                                capped: false,
                            });
                        }
                    }
                }
                Task::SearchStep => self.search_step(),
                Task::Edit(edit) => self.apply_edit(edit),
                Task::Import(import) => self.import_pages(import),
                Task::PageCopy(copy) => self.copy_pages_pdf(copy),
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
}
