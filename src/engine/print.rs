//! Printing.
//!
//! Windows prints each planned side to a GDI device context, using vector
//! output by default and bounded bitmap strips for image or color processing.
//! Other platforms delegate to the system panel or CUPS.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{DocInfo, PrintEvent};

#[cfg(windows)]
pub mod layout;
#[cfg(windows)]
pub mod preview;

#[cfg(windows)]
pub use platform::{
    DeviceSettings, PaperChoice, device_settings, printers, show_properties, target,
};
pub use platform::{Target, prompt};

/// One printer the dialog can send the job to.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterInfo {
    pub name: String,
    pub is_default: bool,
}

/// Paper orientation the job asks the driver for. Pages whose own orientation
/// differs from the paper are turned to match it, as before.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    /// Keep whatever the printer's own settings say.
    #[default]
    Auto,
    Portrait,
    Landscape,
}

/// Two-sided printing, named by which edge the sheet turns on.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Duplex {
    #[default]
    Simplex,
    LongEdge,
    ShortEdge,
}

/// What the print dialog asks of the engine.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetOptions {
    pub selection: Selection,
    pub orientation: Orientation,
    pub duplex: Duplex,
    pub copies: u16,
    pub collate: bool,
    pub layout: layout::Layout,
    pub appearance: layout::Appearance,
}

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
    emit: impl Fn(PrintEvent),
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
    pub fn resolve(&self, page_count: u32) -> Vec<u32> {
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
    mod gdi;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
    use windows::Win32::Graphics::Gdi::{
        CreateDCW, DEVMODE_FIELD_FLAGS, DEVMODEW, DM_COLLATE, DM_COPIES, DM_DUPLEX, DM_IN_BUFFER,
        DM_IN_PROMPT, DM_NUP, DM_ORIENTATION, DM_OUT_BUFFER, DMCOLLATE_FALSE, DMCOLLATE_TRUE,
        DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL, DMNUP_ONEUP, DMORIENT_LANDSCAPE,
        DMORIENT_PORTRAIT, DeleteDC, HDC,
    };
    use windows::Win32::Graphics::Printing::{
        ClosePrinter, DocumentPropertiesW, EnumPrintersW, GetDefaultPrinterW, OpenPrinterW,
        PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_HANDLE, PRINTER_INFO_4W,
    };
    use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
    use windows::Win32::Storage::Xps::{DC_DUPLEX, DC_PAPERNAMES, DC_PAPERS, DeviceCapabilitiesW};
    use windows::Win32::UI::Controls::Dialogs::{
        PD_ALLPAGES, PD_CURRENTPAGE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT, PD_RETURNDC,
        PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW,
        START_PAGE_GENERAL,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::layout::{Appearance, Layout, Paper, Plan};
    use super::{DocInfo, Duplex, Orientation, PrinterInfo, Selection, Source, TargetOptions};

    const MAX_RANGES: usize = 32;
    const FPDF_ANNOT: i32 = 0x01;
    const FPDF_PRINTING: i32 = 0x800;

    pub struct Target {
        dc: isize,
        selection: Selection,
        layout: Layout,
        appearance: Appearance,
        /// Spool to this file instead of the device. Tests use it to drive
        /// a file printer without its save dialog.
        output: Option<PathBuf>,
        /// The DEVMODE the device context was created with. Some drivers keep
        /// reading it until the job starts, so it lives as long as the target.
        _devmode: Option<Vec<u64>>,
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

    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct PaperChoice {
        id: i16,
        name: String,
    }

    impl PaperChoice {
        // Keep the same DMPAPER ids as Windows so a preset made offline can
        // be applied to a printer with localized names for the same formats.
        const STANDARD: [(u32, &'static str, f32, f32); 6] = {
            use windows::Win32::Graphics::Gdi::{
                DMPAPER_A3, DMPAPER_A4, DMPAPER_A5, DMPAPER_B5, DMPAPER_LEGAL, DMPAPER_LETTER,
            };
            [
                (DMPAPER_A4, "A4", 210.0, 297.0),
                (DMPAPER_A3, "A3", 297.0, 420.0),
                (DMPAPER_A5, "A5", 148.0, 210.0),
                (DMPAPER_B5, "B5 (JIS)", 182.0, 257.0),
                (DMPAPER_LETTER, "Letter", 215.9, 279.4),
                (DMPAPER_LEGAL, "Legal", 215.9, 355.6),
            ]
        };

        pub fn standard() -> impl Iterator<Item = Self> {
            Self::STANDARD.into_iter().map(|(id, name, _, _)| Self {
                id: id as i16,
                name: name.into(),
            })
        }

        pub fn standard_size(&self, landscape: bool) -> Option<Paper> {
            Self::STANDARD
                .into_iter()
                .find(|&(id, ..)| id as i16 == self.id)
                .map(|(_, _, w, h)| Paper::standard(w, h, landscape))
        }

        pub fn matches(&self, other: &Self) -> bool {
            self == other || (self.id == other.id && self.standard_size(false).is_some())
        }
    }

    impl std::fmt::Display for PaperChoice {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.name)
        }
    }

    /// Driver-specific IDs and names share an index. The paper name is a
    /// fixed 64-WCHAR entry and may fill it without a terminating NUL.
    fn paper_choices(name: PCWSTR, buffer: &[u64]) -> Vec<PaperChoice> {
        let read = |kind, output| unsafe {
            DeviceCapabilitiesW(
                name,
                PCWSTR::null(),
                kind,
                output,
                Some(devmode_ref(buffer)),
            )
        };
        let count = read(DC_PAPERS, None);
        if !(1..=65535).contains(&count) || read(DC_PAPERNAMES, None) != count {
            return Vec::new();
        }
        let mut ids = vec![0u16; count as usize];
        let mut names = vec![0u16; count as usize * 64];
        if read(DC_PAPERS, Some(PWSTR(ids.as_mut_ptr()))) != count
            || read(DC_PAPERNAMES, Some(PWSTR(names.as_mut_ptr()))) != count
        {
            return Vec::new();
        }
        ids.into_iter()
            .zip(names.as_chunks::<64>().0)
            .filter_map(|(id, raw)| {
                let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
                let name = String::from_utf16_lossy(&raw[..end]).trim().to_owned();
                (!name.is_empty() && id != 0).then_some(PaperChoice {
                    id: id as i16,
                    name,
                })
            })
            .collect()
    }

    /// Preserve private driver settings such as tray and quality.
    #[derive(Debug, Clone)]
    pub struct DeviceSettings {
        printer: String,
        /// Whether the driver takes two-sided jobs at all.
        duplex: bool,
        devmode: Vec<u64>,
        paper: [Paper; 2],
        pub papers: Vec<PaperChoice>,
    }

    impl DeviceSettings {
        pub fn paper_choice(&self) -> Option<PaperChoice> {
            let id = unsafe { devmode_ref(&self.devmode).Anonymous1.Anonymous1.dmPaperSize };
            self.papers.iter().find(|p| p.id == id).cloned()
        }

        pub fn select_paper(&mut self, paper: &PaperChoice) -> Result<(), String> {
            use windows::Win32::Graphics::Gdi::{
                DM_FORMNAME, DM_PAPERLENGTH, DM_PAPERSIZE, DM_PAPERWIDTH,
            };
            let invalid = crate::i18n::pick("打印机不支持该纸张。", "Unsupported paper size.");
            if !self.papers.contains(paper) {
                return Err(invalid.to_owned());
            }
            let mut input = self.devmode.clone();
            let dm = devmode(&mut input);
            dm.dmFields &= !(DM_FORMNAME | DM_PAPERLENGTH | DM_PAPERWIDTH);
            dm.dmFields |= DM_PAPERSIZE;
            dm.Anonymous1.Anonymous1.dmPaperSize = paper.id;
            let wide_name = wide(self.printer.as_ref());
            let name = PCWSTR(wide_name.as_ptr());
            let mut handle = PRINTER_HANDLE::default();
            let updated = unsafe {
                OpenPrinterW(name, &mut handle, None).map_err(|e| e.to_string())?;
                let bytes = DocumentPropertiesW(None, handle, name, None, None, 0);
                let mut data =
                    aligned((bytes.max(0) as usize).max(std::mem::size_of_val(input.as_slice())));
                let rc = DocumentPropertiesW(
                    None,
                    handle,
                    name,
                    Some(devmode(&mut data)),
                    Some(devmode_ref(&input)),
                    (DM_IN_BUFFER | DM_OUT_BUFFER).0,
                );
                let _ = ClosePrinter(handle);
                if rc != 1 {
                    return Err(invalid.to_owned());
                }
                data
            };
            if unsafe { devmode_ref(&updated).Anonymous1.Anonymous1.dmPaperSize } != paper.id {
                return Err(invalid.to_owned());
            }
            self.paper = gdi::probe_paper(name, &updated);
            self.duplex = supports_duplex(name, &updated);
            self.devmode = updated;
            Ok(())
        }

        pub fn can_duplex(&self) -> bool {
            self.duplex
        }

        pub fn paper(&self, orientation: Orientation) -> Paper {
            let landscape = match orientation {
                Orientation::Auto => self.driver_orientation() == Orientation::Landscape,
                Orientation::Portrait => false,
                Orientation::Landscape => true,
            };
            self.paper[usize::from(landscape)]
        }

        pub fn driver_orientation(&self) -> Orientation {
            if unsafe {
                devmode_ref(&self.devmode)
                    .Anonymous1
                    .Anonymous1
                    .dmOrientation
            } == DMORIENT_LANDSCAPE as i16
            {
                Orientation::Landscape
            } else {
                Orientation::Portrait
            }
        }

        pub fn driver_duplex(&self) -> Duplex {
            match devmode_ref(&self.devmode).dmDuplex {
                DMDUP_HORIZONTAL if self.duplex => Duplex::ShortEdge,
                DMDUP_VERTICAL if self.duplex => Duplex::LongEdge,
                _ => Duplex::Simplex,
            }
        }
    }

    /// A DEVMODE followed by the driver's private data. `u64` words keep it
    /// aligned for the struct the printers API reads out of it.
    fn aligned(bytes: usize) -> Vec<u64> {
        vec![0u64; bytes.div_ceil(8)]
    }

    fn devmode(buffer: &mut [u64]) -> &mut DEVMODEW {
        unsafe { &mut *(buffer.as_mut_ptr() as *mut DEVMODEW) }
    }

    fn devmode_ref(buffer: &[u64]) -> &DEVMODEW {
        unsafe { &*(buffer.as_ptr() as *const DEVMODEW) }
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    /// The default printer, if the spooler names one.
    fn default_printer() -> Option<String> {
        let mut length = 0u32;
        unsafe {
            let _ = GetDefaultPrinterW(None, &mut length);
        }
        if length == 0 {
            return None;
        }
        let mut buffer = vec![0u16; length as usize];
        let ok = unsafe { GetDefaultPrinterW(Some(PWSTR(buffer.as_mut_ptr())), &mut length) };
        if !ok.as_bool() {
            return None;
        }
        let end = (length as usize).saturating_sub(1);
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    /// Local and network printers, local first, with the system default marked.
    pub fn printers() -> Result<Vec<PrinterInfo>, String> {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut needed = 0u32;
        let mut count = 0u32;
        unsafe {
            let _ = EnumPrintersW(flags, PCWSTR::null(), 4, None, &mut needed, &mut count);
        }
        if needed == 0 {
            return Ok(Vec::new());
        }

        let mut buffer = aligned(needed as usize);
        unsafe {
            let slice = std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), needed as usize);
            EnumPrintersW(
                flags,
                PCWSTR::null(),
                4,
                Some(slice),
                &mut needed,
                &mut count,
            )
            .map_err(|error| error.to_string())?;

            let default = default_printer();
            let infos = std::slice::from_raw_parts(
                buffer.as_ptr().cast::<PRINTER_INFO_4W>(),
                count as usize,
            );
            Ok(infos
                .iter()
                .filter_map(|info| {
                    let name = PCWSTR(info.pPrinterName.0).to_string().ok()?;
                    Some(PrinterInfo {
                        is_default: default.as_deref() == Some(name.as_str()),
                        name,
                    })
                })
                .collect())
        }
    }

    /// Reads the printer's own DEVMODE, which is what the dialog edits on top of.
    pub fn device_settings(printer: &str) -> Result<DeviceSettings, String> {
        let name = wide(printer.as_ref());
        unsafe {
            let mut handle = PRINTER_HANDLE::default();
            OpenPrinterW(PCWSTR(name.as_ptr()), &mut handle, None)
                .map_err(|error| error.to_string())?;
            let result = read_settings(handle, PCWSTR(name.as_ptr()), printer);
            let _ = ClosePrinter(handle);
            result
        }
    }

    unsafe fn read_settings(
        handle: PRINTER_HANDLE,
        name: PCWSTR,
        printer: &str,
    ) -> Result<DeviceSettings, String> {
        let size = unsafe { DocumentPropertiesW(None, handle, name, None, None, 0) };
        if size < std::mem::size_of::<DEVMODEW>() as i32 {
            let error = std::io::Error::last_os_error();
            return Err(format!(
                "{} {error}",
                crate::i18n::pick(
                    "无法读取打印机设置，请检查驱动或选择其他打印机。",
                    "Cannot load printer settings. Check the driver or select another printer.",
                )
            ));
        }
        let mut buffer = aligned(size as usize);
        let rc = unsafe {
            DocumentPropertiesW(
                None,
                handle,
                name,
                Some(devmode(&mut buffer)),
                None,
                DM_OUT_BUFFER.0,
            )
        };
        if rc < 0 {
            return Err(crate::i18n::pick(
                "无法读取打印机设置。",
                "Could not read the printer settings.",
            )
            .into());
        }
        let duplex = supports_duplex(name, &buffer);
        Ok(DeviceSettings {
            printer: printer.to_owned(),
            duplex,
            paper: gdi::probe_paper(name, &buffer),
            papers: paper_choices(name, &buffer),
            devmode: buffer,
        })
    }

    fn supports_duplex(name: PCWSTR, buffer: &[u64]) -> bool {
        unsafe {
            DeviceCapabilitiesW(
                name,
                PCWSTR::null(),
                DC_DUPLEX,
                None,
                Some(devmode_ref(buffer)),
            ) > 0
        }
    }

    /// Shows the driver's own property sheet and keeps what the user chose.
    /// Returns `false` when it was dismissed.
    pub fn show_properties(owner: isize, settings: &mut DeviceSettings) -> Result<bool, String> {
        let name = wide(settings.printer.as_ref());
        let owner = HWND(owner as *mut c_void);
        unsafe {
            let mut handle = PRINTER_HANDLE::default();
            OpenPrinterW(PCWSTR(name.as_ptr()), &mut handle, None)
                .map_err(|error| error.to_string())?;

            let result = (|| {
                let needed =
                    DocumentPropertiesW(Some(owner), handle, PCWSTR(name.as_ptr()), None, None, 0);
                let current = devmode_ref(&settings.devmode);
                let size = needed.max(current.dmSize as i32 + current.dmDriverExtra as i32);
                if size <= 0 {
                    return Err(crate::i18n::pick(
                        "打印机驱动没有提供属性页。",
                        "The printer driver offers no properties.",
                    )
                    .into());
                }

                let mut updated = aligned(size as usize);
                let rc = DocumentPropertiesW(
                    Some(owner),
                    handle,
                    PCWSTR(name.as_ptr()),
                    Some(devmode(&mut updated)),
                    Some(devmode_ref(&settings.devmode)),
                    (DM_IN_PROMPT | DM_IN_BUFFER | DM_OUT_BUFFER).0,
                );
                // 1 is OK, 2 is Cancel; anything negative is a driver error.
                if rc == 2 {
                    return Ok(false);
                }
                if rc < 1 {
                    return Err(crate::i18n::pick(
                        "打印机属性无法打开。",
                        "The printer properties could not be opened.",
                    )
                    .into());
                }

                settings.devmode = updated;
                settings.duplex = supports_duplex(PCWSTR(name.as_ptr()), &settings.devmode);
                settings.paper = gdi::probe_paper(PCWSTR(name.as_ptr()), &settings.devmode);
                settings.papers = paper_choices(PCWSTR(name.as_ptr()), &settings.devmode);
                Ok(true)
            })();

            let _ = ClosePrinter(handle);
            result
        }
    }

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

        if result.is_err() && !dialog.hDC.is_invalid() {
            unsafe {
                let _ = DeleteDC(dialog.hDC);
            }
        }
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
            layout: Layout::default(),
            appearance: Appearance::default(),
            output: None,
            _devmode: None,
        }))
    }

    /// Opens a device context with the dialog's choices laid over the printer's
    /// own DEVMODE, so driver defaults the dialog does not show survive.
    pub fn target(settings: &DeviceSettings, options: TargetOptions) -> Result<Target, String> {
        let mut buffer = settings.devmode.clone();
        {
            let dm = devmode(&mut buffer);
            let mut fields: DEVMODE_FIELD_FLAGS = dm.dmFields;

            match options.orientation {
                Orientation::Auto => {}
                Orientation::Portrait => {
                    dm.Anonymous1.Anonymous1.dmOrientation = DMORIENT_PORTRAIT as i16;
                    fields |= DM_ORIENTATION;
                }
                Orientation::Landscape => {
                    dm.Anonymous1.Anonymous1.dmOrientation = DMORIENT_LANDSCAPE as i16;
                    fields |= DM_ORIENTATION;
                }
            }

            // Asking for two-sided on a driver without it would fail the job
            // instead of printing single-sided, so leave its own value alone.
            if settings.duplex || options.duplex == Duplex::Simplex {
                dm.dmDuplex = match options.duplex {
                    Duplex::Simplex => DMDUP_SIMPLEX,
                    Duplex::LongEdge => DMDUP_VERTICAL,
                    Duplex::ShortEdge => DMDUP_HORIZONTAL,
                };
                fields |= DM_DUPLEX;
            }

            dm.Anonymous1.Anonymous1.dmCopies = options.copies.clamp(1, 999) as i16;
            if options.copies > 1 {
                dm.dmCollate = if options.collate {
                    DMCOLLATE_TRUE
                } else {
                    DMCOLLATE_FALSE
                };
                fields |= DM_COLLATE;
            }
            // Folio already imposed the pages. Avoid applying driver N-up a second time.
            if fields.contains(DM_NUP) {
                dm.Anonymous2.dmNup = DMNUP_ONEUP;
            }
            dm.dmFields = fields | DM_COPIES;
        }

        let name = wide(settings.printer.as_ref());
        let dc = unsafe {
            CreateDCW(
                PCWSTR::null(),
                PCWSTR(name.as_ptr()),
                PCWSTR::null(),
                Some(devmode_ref(&buffer)),
            )
        };
        if dc.is_invalid() {
            return Err(
                crate::i18n::pick("无法打开打印机。", "Could not open the printer.").into(),
            );
        }

        Ok(Target {
            dc: dc.0 as isize,
            selection: options.selection,
            layout: options.layout,
            appearance: options.appearance,
            output: None,
            _devmode: Some(buffer),
        })
    }

    impl Target {
        pub(crate) fn print_annotations(&self) -> bool {
            self.appearance.annotations
        }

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
                layout: Layout::default(),
                appearance: Appearance::default(),
                output,
                _devmode: None,
            })
        }

        /// The values the job asked the driver for, read back from the
        /// DEVMODE the context was created with.
        #[cfg(test)]
        pub fn requested(&self) -> (i16, i16, i16) {
            let buffer = self._devmode.as_ref().expect("devmode");
            let dm = devmode_ref(buffer);
            unsafe {
                (
                    dm.Anonymous1.Anonymous1.dmOrientation,
                    dm.dmDuplex.0,
                    dm.Anonymous1.Anonymous1.dmCopies,
                )
            }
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
        bitmap_create: unsafe extern "C" fn(i32, i32, i32, *mut c_void, i32) -> *mut c_void,
        bitmap_destroy: unsafe extern "C" fn(*mut c_void),
        render_bitmap: unsafe extern "C" fn(*mut c_void, Page, i32, i32, i32, i32, i32, i32),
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
                    bitmap_create: symbol!(b"FPDFBitmap_CreateEx\0"),
                    bitmap_destroy: symbol!(b"FPDFBitmap_Destroy\0"),
                    render_bitmap: symbol!(b"FPDF_RenderPageBitmap\0"),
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
        plan: Plan,
        metrics: gdi::Metrics,
        next: u32,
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
            let pages = target.selection.resolve(info.pages.len() as u32);
            let metrics = gdi::Metrics::read(HDC(target.dc as *mut c_void))?;
            let plan = Plan::new(&info.pages, &pages, metrics.paper, target.layout)?;
            let mut session = Self::prepare(target, data, plan, metrics)?;
            if cancel.load(Ordering::Acquire) {
                session.cancelled = true;
                return Ok(session);
            }
            session.start(info)?;
            Ok(session)
        }

        fn prepare(
            target: Target,
            data: Data,
            plan: Plan,
            metrics: gdi::Metrics,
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

            Ok(Self {
                pdfium,
                document,
                _data: data,
                target,
                plan,
                metrics,
                next: 0,
                started: false,
                finished: false,
                cancelled: false,
            })
        }

        fn start(&mut self, info: &DocInfo) -> Result<(), String> {
            let name = wide(info.title.as_ref());
            let output = self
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

            if unsafe { StartDocW(self.dc(), &doc_info) } <= 0 {
                let error = std::io::Error::last_os_error();
                return Err(format!(
                    "{} {error}",
                    crate::i18n::pick(
                        "打印机未接受任务。",
                        "Printer did not accept the print job.",
                    )
                ));
            }
            self.started = true;
            Ok(())
        }

        fn dc(&self) -> HDC {
            HDC(self.target.dc as *mut c_void)
        }

        /// Prints one physical side. Returns progress, or `None` once the job has
        /// been handed to the spooler (or cancelled).
        pub fn step(&mut self, cancel: &AtomicBool) -> Result<Option<(u32, u32)>, String> {
            if self.cancelled || cancel.load(Ordering::Acquire) {
                self.cancelled = true;
                return Ok(None);
            }

            let dc = self.dc();

            let Some(side) = self.plan.side(self.next) else {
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

            for item in &side.items {
                if cancel.load(Ordering::Acquire) {
                    self.cancelled = true;
                    return Ok(None);
                }
                self.draw_page(item, cancel)?;
            }
            if cancel.load(Ordering::Acquire) {
                self.cancelled = true;
                return Ok(None);
            }
            self.metrics.decorate(dc, &side)?;

            if unsafe { EndPage(dc) } <= 0 {
                return Err(
                    crate::i18n::pick("打印机停止响应。", "Printer stopped responding.").into(),
                );
            }

            self.next += 1;

            Ok(Some((self.next, self.plan.count)))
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

    /// The dialog's choices must land in the DEVMODE the context is created
    /// with; a driver ignores dmOrientation/dmDuplex/dmCopies otherwise.
    #[test]
    fn target_writes_orientation_duplex_and_copies_into_the_devmode() {
        use windows::Win32::Graphics::Gdi::{DMDUP_SIMPLEX, DMORIENT_LANDSCAPE};

        let _engine = crate::engine::tests::open_fixture();
        let settings = device_settings("Microsoft Print to PDF").expect("read settings");
        let target = target(
            &settings,
            TargetOptions {
                selection: Selection::Pages(vec![0]),
                orientation: Orientation::Landscape,
                duplex: Duplex::Simplex,
                copies: 3,
                collate: true,
                layout: layout::Layout::default(),
                appearance: layout::Appearance::default(),
            },
        )
        .expect("open printer");

        assert_eq!(
            target.requested(),
            (DMORIENT_LANDSCAPE as i16, DMDUP_SIMPLEX.0, 3)
        );
    }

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
