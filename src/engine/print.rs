//! Printing.
//!
//! On Windows the system print dialog hands back a printer device context and
//! PDFium draws each page straight onto it, so text and vector art reach the
//! printer as text and vector art rather than as a bitmap. Elsewhere the file
//! is handed to the system spooler.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{DocInfo, PrintEvent};

pub use platform::{Target, prompt};

pub(crate) enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

pub(crate) fn run_job(
    request: u64,
    target: Target,
    info: Arc<DocInfo>,
    source: Source,
    cancel: Arc<AtomicBool>,
    emit: Box<dyn Fn(PrintEvent) + Send + 'static>,
) {
    if cancel.load(Ordering::Acquire) {
        emit(PrintEvent::Finished {
            request,
            cancelled: true,
        });
        return;
    }

    let mut session = match platform::Session::begin_source(target, &info, source, &cancel) {
        Ok(session) => session,
        Err(error) => {
            emit(PrintEvent::Failed { request, error });
            return;
        }
    };

    loop {
        if cancel.load(Ordering::Acquire) {
            drop(session);
            emit(PrintEvent::Finished {
                request,
                cancelled: true,
            });
            return;
        }
        match session.step(&cancel) {
            Ok(Some((done, total))) => {
                emit(PrintEvent::Progress {
                    request,
                    done,
                    total,
                });
            }
            Ok(None) => {
                let cancelled = session.was_cancelled() || cancel.load(Ordering::Acquire);
                drop(session);
                emit(PrintEvent::Finished { request, cancelled });
                return;
            }
            Err(error) => {
                drop(session);
                emit(PrintEvent::Failed { request, error });
                return;
            }
        }
    }
}

/// What the user chose in the print dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    All,
    /// Zero-based page indices, in print order.
    #[cfg_attr(not(windows), allow(dead_code))]
    Pages(Vec<u32>),
}

impl Selection {
    fn resolve(&self, page_count: u32) -> Vec<u32> {
        match self {
            Selection::All => (0..page_count).collect(),
            Selection::Pages(pages) => pages
                .iter()
                .copied()
                .filter(|page| *page < page_count)
                .collect(),
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
    use windows::Win32::Graphics::Gdi::{
        DeleteDC, GetDeviceCaps, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, VERTRES,
    };
    use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
    use windows::Win32::UI::Controls::Dialogs::{
        PD_ALLPAGES, PD_CURRENTPAGE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT, PD_RETURNDC,
        PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW,
        START_PAGE_GENERAL,
    };
    use windows::core::PCWSTR;

    use super::{DocInfo, Selection, Source};

    const MAX_RANGES: usize = 32;

    const FPDF_ANNOT: i32 = 0x01;
    const FPDF_PRINTING: i32 = 0x800;

    pub struct Target {
        dc: isize,
        selection: Selection,
        /// Spool to this file instead of the device. Tests use it to drive
        /// a file printer without its save dialog.
        output: Option<PathBuf>,
    }

    // The device context is only ever used by the engine thread once the
    // dialog has returned it.
    unsafe impl Send for Target {}

    impl Drop for Target {
        fn drop(&mut self) {
            if self.dc != 0 {
                unsafe {
                    let _ = DeleteDC(HDC(self.dc as *mut c_void));
                }
            }
        }
    }

    /// Shows the system print dialog. Blocks until it is dismissed, so call
    /// it off the UI thread. `Ok(None)` means the user cancelled.
    pub fn prompt(
        owner: isize,
        page_count: u32,
        current_page: u32,
    ) -> Result<Option<Target>, String> {
        let mut ranges = [PRINTPAGERANGE::default(); MAX_RANGES];

        let mut dialog = PRINTDLGEXW {
            lStructSize: std::mem::size_of::<PRINTDLGEXW>() as u32,
            hwndOwner: HWND(owner as *mut c_void),
            Flags: PD_RETURNDC | PD_ALLPAGES | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
            nMaxPageRanges: MAX_RANGES as u32,
            lpPageRanges: ranges.as_mut_ptr(),
            nMinPage: 1,
            nMaxPage: page_count.max(1),
            nCopies: 1,
            nStartPage: START_PAGE_GENERAL,
            ..Default::default()
        };

        let result = unsafe { PrintDlgExW(&mut dialog) };

        let release = |handle: HGLOBAL| {
            if !handle.is_invalid() {
                unsafe {
                    let _ = GlobalFree(Some(handle));
                }
            }
        };
        release(dialog.hDevMode);
        release(dialog.hDevNames);

        result.map_err(|error| match crate::i18n::current() {
            crate::i18n::Language::Zh => format!("打印对话框无法打开：{error}"),
            crate::i18n::Language::En => format!("Could not open print dialog: {error}"),
        })?;

        if dialog.dwResultAction != PD_RESULT_PRINT || dialog.hDC.is_invalid() {
            if !dialog.hDC.is_invalid() {
                unsafe {
                    let _ = DeleteDC(dialog.hDC);
                }
            }
            return Ok(None);
        }

        let selection = if dialog.Flags.contains(PD_CURRENTPAGE) {
            Selection::Pages(vec![current_page])
        } else if dialog.Flags.contains(PD_PAGENUMS) {
            let count = (dialog.nPageRanges as usize).min(MAX_RANGES);

            Selection::Pages(
                ranges[..count]
                    .iter()
                    .flat_map(|range| {
                        let from = range.nFromPage.max(1);
                        let to = range.nToPage.max(from);
                        (from - 1)..to
                    })
                    .collect(),
            )
        } else {
            Selection::All
        };

        Ok(Some(Target {
            dc: dialog.hDC.0 as isize,
            selection,
            output: None,
        }))
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    impl Target {
        /// Targets a printer by name without showing a dialog.
        #[cfg(test)]
        pub fn printer(
            name: &str,
            selection: Selection,
            output: Option<PathBuf>,
        ) -> Result<Self, String> {
            let name = wide(name.as_ref());
            let dc = unsafe {
                windows::Win32::Graphics::Gdi::CreateDCW(
                    PCWSTR::null(),
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    None,
                )
            };

            if dc.is_invalid() {
                return Err(
                    crate::i18n::pick("无法打开打印机。", "Could not open printer.").into(),
                );
            }

            Ok(Self {
                dc: dc.0 as isize,
                selection,
                output,
            })
        }
    }

    type Document = *mut c_void;
    type Page = *mut c_void;

    /// The handful of PDFium entry points needed to draw onto a device
    /// context. PDFium is already loaded and initialised by the engine; this
    /// only takes another reference to the same module.
    struct Pdfium {
        load: unsafe extern "C" fn(*const c_void, usize, *const i8) -> Document,
        close: unsafe extern "C" fn(Document),
        load_page: unsafe extern "C" fn(Document, i32) -> Page,
        close_page: unsafe extern "C" fn(Page),
        page_width: unsafe extern "C" fn(Page) -> f32,
        page_height: unsafe extern "C" fn(Page) -> f32,
        render: unsafe extern "C" fn(HDC, Page, i32, i32, i32, i32, i32, i32),
        _library: libloading::Library,
    }

    impl Pdfium {
        fn load() -> Result<Self, String> {
            let path = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join("pdfium.dll")))
                .filter(|path| path.exists())
                .unwrap_or_else(|| PathBuf::from("pdfium.dll"));

            unsafe {
                let library = libloading::Library::new(path).map_err(|error| error.to_string())?;

                macro_rules! symbol {
                    ($name:literal) => {
                        *library
                            .get($name)
                            .map_err(|error: libloading::Error| error.to_string())?
                    };
                }

                Ok(Self {
                    load: symbol!(b"FPDF_LoadMemDocument64\0"),
                    close: symbol!(b"FPDF_CloseDocument\0"),
                    load_page: symbol!(b"FPDF_LoadPage\0"),
                    close_page: symbol!(b"FPDF_ClosePage\0"),
                    page_width: symbol!(b"FPDF_GetPageWidthF\0"),
                    page_height: symbol!(b"FPDF_GetPageHeightF\0"),
                    render: symbol!(b"FPDF_RenderPage\0"),
                    _library: library,
                })
            }
        }
    }

    enum Data {
        Mapped(memmap2::Mmap),
        Owned(Vec<u8>),
    }
    impl Data {
        fn bytes(&self) -> &[u8] {
            match self {
                Self::Mapped(data) => data,
                Self::Owned(data) => data,
            }
        }
    }

    pub struct Session {
        pdfium: Pdfium,
        document: Document,
        // PDFium reads from the mapping for as long as the document is open.
        _data: Data,
        target: Target,
        pages: Vec<u32>,
        next: usize,
        started: bool,
        finished: bool,
        cancelled: bool,
    }

    impl Session {
        pub fn was_cancelled(&self) -> bool {
            self.cancelled
        }

        pub fn begin_source(
            target: Target,
            info: &DocInfo,
            source: Source,
            cancel: &AtomicBool,
        ) -> Result<Self, String> {
            match source {
                Source::File(path) => {
                    let file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
                    let data =
                        unsafe { memmap2::Mmap::map(&file) }.map_err(|error| error.to_string())?;
                    Self::begin_data(target, info, Data::Mapped(data), cancel)
                }
                Source::Bytes(bytes) => Self::begin_data(target, info, Data::Owned(bytes), cancel),
            }
        }

        #[cfg(test)]
        pub fn begin(target: Target, info: &DocInfo) -> Result<Self, String> {
            let cancel = AtomicBool::new(false);
            Self::begin_source(target, info, Source::File(info.path.clone()), &cancel)
        }

        fn begin_data(
            target: Target,
            info: &DocInfo,
            data: Data,
            cancel: &AtomicBool,
        ) -> Result<Self, String> {
            let (pdfium, document) = {
                let _exclusive = crate::engine::worker::exclusive();
                let pdfium = Pdfium::load()?;
                let document = unsafe {
                    (pdfium.load)(
                        data.bytes().as_ptr().cast(),
                        data.bytes().len(),
                        std::ptr::null(),
                    )
                };
                (pdfium, document)
            };

            if document.is_null() {
                return Err(crate::i18n::pick(
                    "无法打开待打印文档。",
                    "Could not open document for printing.",
                )
                .into());
            }

            let pages = target.selection.resolve(info.pages.len() as u32);

            let mut session = Self {
                pdfium,
                document,
                _data: data,
                target,
                pages,
                next: 0,
                started: false,
                finished: false,
                cancelled: false,
            };

            if cancel.load(Ordering::Acquire) {
                session.cancelled = true;
                return Ok(session);
            }

            let name = wide(info.title.as_ref());
            let output = session
                .target
                .output
                .as_ref()
                .map(|path| wide(path.as_os_str()));
            let doc_info = DOCINFOW {
                cbSize: std::mem::size_of::<DOCINFOW>() as i32,
                lpszDocName: PCWSTR(name.as_ptr()),
                lpszOutput: output
                    .as_ref()
                    .map_or(PCWSTR::null(), |output| PCWSTR(output.as_ptr())),
                ..Default::default()
            };

            if unsafe { StartDocW(session.dc(), &doc_info) } <= 0 {
                return Err(crate::i18n::pick(
                    "打印机未接受任务。",
                    "Printer did not accept the print job.",
                )
                .into());
            }
            session.started = true;

            Ok(session)
        }

        fn dc(&self) -> HDC {
            HDC(self.target.dc as *mut c_void)
        }

        /// Prints one page. Returns progress, or `None` once the job has
        /// been handed to the spooler (or cancelled).
        pub fn step(&mut self, cancel: &AtomicBool) -> Result<Option<(u32, u32)>, String> {
            if self.cancelled || cancel.load(Ordering::Acquire) {
                self.cancelled = true;
                return Ok(None);
            }

            let dc = self.dc();

            let Some(index) = self.pages.get(self.next).copied() else {
                if cancel.load(Ordering::Acquire) {
                    self.cancelled = true;
                    return Ok(None);
                }
                self.finished = true;

                return if unsafe { EndDoc(dc) } > 0 {
                    Ok(None)
                } else {
                    Err(
                        crate::i18n::pick("打印机拒绝了任务。", "Printer rejected the print job.")
                            .into(),
                    )
                };
            };

            if unsafe { StartPage(dc) } <= 0 {
                return Err(
                    crate::i18n::pick("打印机停止响应。", "Printer stopped responding.").into(),
                );
            }

            {
                let _exclusive = crate::engine::worker::exclusive();
                let page = unsafe { (self.pdfium.load_page)(self.document, index as i32) };

                if !page.is_null() {
                    unsafe {
                        // Device units of the printable area, whose origin is
                        // also the origin of the device context.
                        let area = (
                            GetDeviceCaps(Some(dc), HORZRES),
                            GetDeviceCaps(Some(dc), VERTRES),
                        );
                        let dpi = (
                            GetDeviceCaps(Some(dc), LOGPIXELSX) as f32,
                            GetDeviceCaps(Some(dc), LOGPIXELSY) as f32,
                        );

                        let mut size = (
                            (self.pdfium.page_width)(page),
                            (self.pdfium.page_height)(page),
                        );

                        // Turn the page when that matches the paper's orientation.
                        let rotate = (size.0 > size.1) != (area.0 > area.1);
                        if rotate {
                            size = (size.1, size.0);
                        }

                        let natural = (size.0 / 72.0 * dpi.0, size.1 / 72.0 * dpi.1);
                        // Print at actual size, shrinking only when the page
                        // would not fit the printable area.
                        let fit = (area.0 as f32 / natural.0)
                            .min(area.1 as f32 / natural.1)
                            .min(1.0);
                        let width = (natural.0 * fit).round() as i32;
                        let height = (natural.1 * fit).round() as i32;

                        (self.pdfium.render)(
                            dc,
                            page,
                            (area.0 - width) / 2,
                            (area.1 - height) / 2,
                            width,
                            height,
                            if rotate { 1 } else { 0 },
                            FPDF_ANNOT | FPDF_PRINTING,
                        );

                        (self.pdfium.close_page)(page);
                    }
                }
            }

            if unsafe { EndPage(dc) } <= 0 {
                return Err(
                    crate::i18n::pick("打印机停止响应。", "Printer stopped responding.").into(),
                );
            }

            self.next += 1;

            Ok(Some((self.next as u32, self.pages.len() as u32)))
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                if self.started && !self.finished {
                    let _ = AbortDoc(self.dc());
                }

                let _exclusive = crate::engine::worker::exclusive();
                (self.pdfium.close)(self.document);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::PathBuf;
    #[cfg(not(target_os = "macos"))]
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{DocInfo, Selection, Source};

    pub struct Target {
        selection: Selection,
    }

    /// There is no portable print dialog; the whole document goes to the
    /// default printer.
    pub fn prompt(
        _owner: isize,
        _page_count: u32,
        _current_page: u32,
    ) -> Result<Option<Target>, String> {
        Ok(Some(Target {
            selection: Selection::All,
        }))
    }

    pub struct Session {
        path: PathBuf,
        pages: Vec<u32>,
        sent: bool,
        temporary: bool,
        cancelled: bool,
    }

    impl Session {
        pub fn was_cancelled(&self) -> bool {
            self.cancelled
        }

        pub fn begin_source(
            target: Target,
            info: &DocInfo,
            source: Source,
            _cancel: &AtomicBool,
        ) -> Result<Self, String> {
            match source {
                Source::File(path) => Ok(Self {
                    path,
                    pages: target.selection.resolve(info.pages.len() as u32),
                    sent: false,
                    temporary: false,
                    cancelled: false,
                }),
                Source::Bytes(bytes) => Self::begin_current(target, info, bytes),
            }
        }

        pub fn begin_current(
            target: Target,
            info: &DocInfo,
            bytes: Vec<u8>,
        ) -> Result<Self, String> {
            use std::io::Write;
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let path = std::env::temp_dir().join(format!(
                "folio-flow-print-{}-{}.pdf",
                std::process::id(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .map_err(|e| e.to_string())?;
            if let Err(error) = file.write_all(&bytes) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(error.to_string());
            }
            Ok(Self {
                path,
                pages: target.selection.resolve(info.pages.len() as u32),
                sent: false,
                temporary: true,
                cancelled: false,
            })
        }

        pub fn step(&mut self, cancel: &AtomicBool) -> Result<Option<(u32, u32)>, String> {
            if self.cancelled || cancel.load(Ordering::Acquire) {
                self.cancelled = true;
                return Ok(None);
            }
            if self.sent {
                return Ok(None);
            }

            #[cfg(target_os = "macos")]
            {
                let path = self.path.clone();
                let temporary = std::mem::take(&mut self.temporary);
                let printed = macos_show_print_dialog(path, temporary)?;
                self.cancelled = !printed;
                if self.cancelled {
                    return Ok(None);
                }
            }

            #[cfg(not(target_os = "macos"))]
            {
                let status = Command::new("lp")
                    .arg("--")
                    .arg(&self.path)
                    .status()
                    .map_err(|_| {
                        crate::i18n::pick(
                            "打印需要 lp 命令（CUPS），当前未找到。",
                            "Printing requires the lp command (CUPS), which was not found.",
                        )
                        .to_owned()
                    })?;

                if !status.success() {
                    return Err(crate::i18n::pick(
                        "打印后台程序拒绝了此文档。",
                        "The print spooler rejected this document.",
                    )
                    .into());
                }
            }

            self.sent = true;

            let total = self.pages.len() as u32;
            Ok(Some((total, total)))
        }
    }

    #[cfg(target_os = "macos")]
    struct MacPrintPayload {
        path: PathBuf,
        temporary: bool,
        tx: std::sync::mpsc::SyncSender<Result<bool, String>>,
    }

    #[cfg(target_os = "macos")]
    unsafe extern "C" fn macos_run_print_panel(ctx: *mut std::ffi::c_void) {
        use std::ffi::CString;

        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject, Bool};

        let payload = unsafe { Box::from_raw(ctx.cast::<MacPrintPayload>()) };

        let result = unsafe {
            let load_pdfkit = || -> Option<()> {
                let nsstring_cls = AnyClass::get(c"NSString")?;
                let nsbundle_cls = AnyClass::get(c"NSBundle")?;
                let fw_cstr = CString::new("/System/Library/Frameworks/PDFKit.framework").ok()?;
                let fw_path: *mut AnyObject =
                    msg_send![nsstring_cls, stringWithUTF8String: fw_cstr.as_ptr()];
                if fw_path.is_null() {
                    return None;
                }
                let bundle: *mut AnyObject = msg_send![nsbundle_cls, bundleWithPath: fw_path];
                if !bundle.is_null() {
                    let _: Bool = msg_send![bundle, load];
                }
                Some(())
            };
            let _ = load_pdfkit();

            let open_panel = || -> Option<bool> {
                let nsstring_cls = AnyClass::get(c"NSString")?;
                let nsurl_cls = AnyClass::get(c"NSURL")?;
                let pdfdoc_cls = AnyClass::get(c"PDFDocument")?;
                let print_info_cls = AnyClass::get(c"NSPrintInfo")?;

                let path_str = payload.path.to_str()?;
                let cpath = CString::new(path_str).ok()?;
                let nspath: *mut AnyObject =
                    msg_send![nsstring_cls, stringWithUTF8String: cpath.as_ptr()];
                if nspath.is_null() {
                    return None;
                }
                let url: *mut AnyObject = msg_send![nsurl_cls, fileURLWithPath: nspath];
                if url.is_null() {
                    return None;
                }
                let doc_alloc: *mut AnyObject = msg_send![pdfdoc_cls, alloc];
                let pdf_doc: *mut AnyObject = msg_send![doc_alloc, initWithURL: url];
                if pdf_doc.is_null() {
                    return None;
                }

                let shared_info: *mut AnyObject = msg_send![print_info_cls, sharedPrintInfo];
                let print_info: *mut AnyObject = msg_send![shared_info, copy];
                if print_info.is_null() {
                    let _: () = msg_send![pdf_doc, release];
                    return None;
                }
                let _: () = msg_send![print_info, setHorizontallyCentered: Bool::YES];
                let _: () = msg_send![print_info, setVerticallyCentered: Bool::YES];

                // `PDFPrintScalingMode::PageScaleToFit = 1`
                let op: *mut AnyObject = msg_send![
                    pdf_doc,
                    printOperationForPrintInfo: print_info,
                    scalingMode: 1isize,
                    autoRotate: Bool::YES
                ];
                let printed = if !op.is_null() {
                    let _: () = msg_send![op, setShowsPrintPanel: Bool::YES];
                    let _: () = msg_send![op, setShowsProgressPanel: Bool::YES];
                    let ok: Bool = msg_send![op, runOperation];
                    Some(ok.as_bool())
                } else {
                    None
                };
                let _: () = msg_send![print_info, release];
                let _: () = msg_send![pdf_doc, release];
                printed
            };
            open_panel().ok_or_else(|| {
                crate::i18n::pick(
                    "无法打开 macOS 系统打印窗口。",
                    "Could not open the macOS print dialog.",
                )
                .to_owned()
            })
        };

        if payload.temporary {
            let _ = std::fs::remove_file(&payload.path);
        }
        let _ = payload.tx.send(result);
    }

    #[cfg(target_os = "macos")]
    fn macos_show_print_dialog(path: PathBuf, temporary: bool) -> Result<bool, String> {
        use std::ffi::c_void;

        unsafe extern "C" {
            static _dispatch_main_q: c_void;
            fn dispatch_async_f(
                queue: *const c_void,
                context: *mut c_void,
                work: unsafe extern "C" fn(*mut c_void),
            );
        }

        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let payload = Box::into_raw(Box::new(MacPrintPayload {
            path,
            temporary,
            tx,
        }));
        unsafe {
            dispatch_async_f(
                std::ptr::addr_of!(_dispatch_main_q),
                payload.cast::<c_void>(),
                macos_run_print_panel,
            );
        }
        rx.recv().unwrap_or_else(|_| {
            Err(crate::i18n::pick(
                "系统打印窗口意外中断。",
                "The system print dialog closed unexpectedly.",
            )
            .to_owned())
        })
    }
    impl Drop for Session {
        fn drop(&mut self) {
            if self.temporary {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::engine::PageSize;

    /// Prints the fixture through the driver every Windows install ships,
    /// which writes a PDF, and checks that pages came out the other end.
    #[test]
    fn prints_to_a_file_printer() {
        let fixture = crate::engine::tests::fixture_path();
        let output = std::env::temp_dir().join(format!("folio-print-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&output);

        let info = DocInfo {
            id: 1,
            path: fixture,
            title: "Folio print test".into(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                2
            ],
            outline: Vec::new(),
        };

        // PDFium must be initialised before the session borrows it.
        let _engine = crate::engine::tests::open_fixture();

        let target = Target::printer(
            "Microsoft Print to PDF",
            Selection::All,
            Some(output.clone()),
        )
        .expect("open printer");
        let mut session = platform::Session::begin(target, &info).expect("begin job");
        let cancel = AtomicBool::new(false);
        let mut pages = 0;

        while let Some((done, total)) = session.step(&cancel).expect("print page") {
            assert_eq!(total, 2);
            pages = done;
        }

        drop(session);

        assert_eq!(pages, 2);

        let printed = std::fs::read(&output).expect("printer wrote a file");
        let _ = std::fs::remove_file(&output);

        assert!(printed.starts_with(b"%PDF"), "output is a PDF");
        assert!(printed.len() > 2_000, "output has content");
    }

    #[test]
    fn cancelled_print_job_exits_cleanly_without_writing_output() {
        let fixture = crate::engine::tests::fixture_path();
        let output =
            std::env::temp_dir().join(format!("folio-print-cancel-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&output);

        let info = Arc::new(DocInfo {
            id: 1,
            path: fixture.clone(),
            title: "Folio print cancel test".into(),
            pages: vec![
                PageSize {
                    width: 612.0,
                    height: 792.0,
                };
                2
            ],
            outline: Vec::new(),
        });

        let _engine = crate::engine::tests::open_fixture();

        let target = Target::printer(
            "Microsoft Print to PDF",
            Selection::All,
            Some(output.clone()),
        )
        .expect("open printer");
        let cancel = Arc::new(AtomicBool::new(true));
        let (tx, rx) = std::sync::mpsc::channel();
        run_job(
            7,
            target,
            info,
            Source::File(fixture),
            cancel,
            Box::new(move |event| {
                let _ = tx.send(event);
            }),
        );

        let event = rx.try_recv().expect("expected Finished event");
        assert!(matches!(
            event,
            PrintEvent::Finished {
                request: 7,
                cancelled: true
            }
        ));
        assert!(
            !output.exists(),
            "cancelled print job must not write an output file"
        );
    }
}
