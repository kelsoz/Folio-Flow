//! Windows frame, resize hit-testing, and DPI-aware cursors.
//!
//! The subclass window procedure paints the border and applies cursor changes,
//! so those two stay together.

use iced::Task;
use iced::window;

#[cfg(windows)]
use super::window_handle;
use crate::app::Message;
use crate::ui::theme::Palette;

#[cfg(target_os = "macos")]
use super::macos;

fn colorref(color: iced::Color) -> u32 {
    let red = (color.r * 255.0).round() as u32;
    let green = (color.g * 255.0).round() as u32;
    let blue = (color.b * 255.0).round() as u32;

    red | (green << 8) | (blue << 16)
}

pub(crate) fn window_border_color(palette: Palette) -> u32 {
    colorref(palette.border)
}

/// The saved logical rect has to meet a monitor. A disconnected display leaves
/// the origin off-screen, and the next launch would otherwise open there.
#[cfg(windows)]
pub(crate) fn saved_origin_on_screen(x: f32, y: f32, width: f32, height: f32) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    use windows::Win32::UI::HiDpi::GetDpiForSystem;

    if !x.is_finite() || !y.is_finite() || width <= 0.0 || height <= 0.0 {
        return false;
    }
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
    let rect = RECT {
        left: (x * scale).round() as i32,
        top: (y * scale).round() as i32,
        right: ((x + width) * scale).round() as i32,
        bottom: ((y + height) * scale).round() as i32,
    };
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }
    // SAFETY: `rect` is a local value and the call does not retain it.
    !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// `DWMWA_COLOR_DEFAULT`: let DWM paint the frame. With "accent color on title
/// bars and window borders" enabled, DWM itself uses the accent only while the
/// window is active. macOS has no such setting.
#[cfg(any(windows, test))]
pub(crate) const SYSTEM_BORDER: u32 = 0xFFFF_FFFF;

/// Windows-only border choice. When the system accent-on-borders setting is on,
/// return [`SYSTEM_BORDER`] so the window frame keeps the built-in active and
/// inactive colors. Otherwise keep Folio Flow's own border.
#[cfg(any(windows, test))]
pub(crate) fn border_color_with_accent(app_border: u32, prevalence: Option<u32>) -> u32 {
    if prevalence == Some(1) {
        SYSTEM_BORDER
    } else {
        app_border
    }
}

pub(crate) fn window_canvas_color(palette: Palette) -> u32 {
    colorref(palette.canvas)
}

pub(crate) fn shape_window_task(
    target: window::Id,
    process_entry: bool,
    border_color: u32,
    canvas_color: u32,
    dark: bool,
) -> Task<Message> {
    Task::done(target)
        .then(move |id| {
            window::run(id, move |window| {
                shape_window(window, border_color, canvas_color, dark, process_entry)
            })
        })
        .discard()
}

pub(crate) fn prepare_window_task(
    target: window::Id,
    process_entry: bool,
    border_color: u32,
    canvas_color: u32,
    dark: bool,
) -> Task<Message> {
    Task::done(target).then(move |id| {
        window::run(id, move |window| {
            shape_window(window, border_color, canvas_color, dark, process_entry);
            crate::trace::mark("window shown");
            #[cfg(windows)]
            snapshot("UI ready", window_handle(window));
        })
        .discard()
        .chain(window::set_mode(id, window::Mode::Windowed))
    })
}

#[cfg(windows)]
fn canvas_brush_for(color: u32) -> Option<windows::Win32::Graphics::Gdi::HBRUSH> {
    use std::ffi::c_void;

    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};

    let mut cache = CANVAS_BRUSHES.lock().ok()?;
    if let Some(&raw) = cache.get(&color) {
        return Some(HBRUSH(raw as *mut c_void));
    }

    // SAFETY: cached for the lifetime of the process (at most two theme canvas
    // colors) so `GCLP_HBRBACKGROUND` never references a deleted brush.
    let brush = unsafe { CreateSolidBrush(COLORREF(color)) };
    if brush.is_invalid() {
        return None;
    }
    cache.insert(color, brush.0 as isize);
    Some(brush)
}

fn shape_window(
    window: &dyn window::Window,
    border_color: u32,
    canvas_color: u32,
    dark: bool,
    _process_entry: bool,
) {
    #[cfg(windows)]
    {
        let hwnd = window_handle(window);
        if hwnd != 0 {
            shape_hwnd(hwnd, border_color, canvas_color, dark, _process_entry);
        }
    }

    #[cfg(target_os = "macos")]
    {
        // No accent-on-border setting on macOS. Leave the system title bar alone.
        macos::configure_window(window, dark);
        let _ = (border_color, canvas_color);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (window, border_color, canvas_color, dark);
}

#[cfg(windows)]
static STARTUP_DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
#[cfg(windows)]
static ENTRY_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
const STARTUP_FRAME_FINISHED: isize = -1; // Not a live HWND.

/// Stop drawing startup chrome only once the first real frame was accepted.
#[cfg(windows)]
pub(crate) fn finish_startup_frame() {
    ENTRY_WINDOW.store(STARTUP_FRAME_FINISHED, std::sync::atomic::Ordering::Release);
    crate::trace::mark("startup mark retired");
}

/// Remembers the frame colors before the first OS window exists.
#[cfg(windows)]
pub(crate) fn arm_startup_frame(border: u32, canvas: u32, dark: bool) {
    use std::sync::atomic::Ordering;

    APP_BORDER_COLOR.store(border, Ordering::Release);
    CANVAS_COLOR.store(canvas, Ordering::Release);
    STARTUP_DARK.store(dark, Ordering::Release);
    crate::trace::detail("theme", || {
        format!(
            "dark={dark} canvas_rgb=#{:02X}{:02X}{:02X}",
            canvas & 255,
            (canvas >> 8) & 255,
            (canvas >> 16) & 255
        )
    });
}

/// Shapes a just-created window and hides it from DWM until [`reveal_native_window`].
#[cfg(windows)]
pub(crate) fn acknowledge_native_window(hwnd: isize) {
    use std::sync::atomic::Ordering;

    if hwnd == 0 {
        return;
    }
    let entry = ENTRY_WINDOW
        .compare_exchange(0, hwnd, Ordering::AcqRel, Ordering::Acquire)
        .is_ok();
    shape_hwnd(
        hwnd,
        APP_BORDER_COLOR.load(Ordering::Acquire),
        CANVAS_COLOR.load(Ordering::Acquire),
        STARTUP_DARK.load(Ordering::Acquire),
        entry,
    );
    snapshot("prepared", hwnd);
    set_cloaked(hwnd, true);
}

/// Paints the canvas before DWM shows the window. On the first window,
/// the brand mark makes that early frame read as intentional startup UI.
#[cfg(windows)]
pub(crate) fn reveal_native_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    snapshot("before reveal", hwnd);
    paint_client(hwnd);
    set_cloaked(hwnd, false);
    crate::trace::mark("window acknowledged");
    snapshot("revealed", hwnd);
}

#[cfg(windows)]
fn snapshot(stage: &'static str, bits: isize) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetSystemMetrics, GetWindowLongW, GetWindowRect,
        IsWindowVisible, IsZoomed, SM_REMOTESESSION,
    };

    crate::trace::detail(stage, || {
        let hwnd = HWND(bits as _);
        let attribute = |key: DWMWINDOWATTRIBUTE| {
            let mut value = 0u32;
            // SAFETY: these three DWM attributes all return a 32-bit value.
            match unsafe {
                DwmGetWindowAttribute(hwnd, key, (&raw mut value).cast(), size_of::<u32>() as u32)
            } {
                Ok(()) => value.to_string(),
                Err(e) => format!("error({:#010x})", e.code().0),
            }
        };
        let dimensions = |r: RECT| format!("{}x{}", r.right - r.left, r.bottom - r.top);
        let mut outer = RECT::default();
        let mut client = RECT::default();
        // SAFETY: queried synchronously on the window thread with live output buffers.
        unsafe {
            let outer = GetWindowRect(hwnd, &mut outer)
                .map(|_| dimensions(outer))
                .unwrap_or_else(|_| "unknown".into());
            let client = GetClientRect(hwnd, &mut client)
                .map(|_| dimensions(client))
                .unwrap_or_else(|_| "unknown".into());
            format!(
                "outer_px={outer} client_px={client} dpi={} visible={} maximized={} remote={} style={:#010x} exstyle={:#010x} cloaked={} corner_preference={} border_px={}",
                GetDpiForWindow(hwnd),
                IsWindowVisible(hwnd).as_bool(),
                IsZoomed(hwnd).as_bool(),
                GetSystemMetrics(SM_REMOTESESSION) != 0,
                GetWindowLongW(hwnd, GWL_STYLE),
                GetWindowLongW(hwnd, GWL_EXSTYLE),
                attribute(DWMWA_CLOAKED),
                attribute(DWMWA_WINDOW_CORNER_PREFERENCE),
                attribute(DWMWA_VISIBLE_FRAME_BORDER_THICKNESS)
            )
        }
    });
}

#[cfg(windows)]
fn dwm_result(label: &'static str, result: windows::core::Result<()>) {
    crate::trace::detail(label, || match result {
        Ok(()) => "ok".into(),
        Err(e) => format!("error({:#010x})", e.code().0),
    });
}

#[cfg(windows)]
fn set_cloaked(hwnd_bits: isize, cloaked: bool) {
    use std::ffi::c_void;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmFlush, DwmSetWindowAttribute};

    let hwnd = HWND(hwnd_bits as *mut c_void);
    let value = u32::from(cloaked);
    // SAFETY: `hwnd` is the live window, and `value` is the BOOL DWM expects.
    unsafe {
        dwm_result(
            if cloaked { "cloak" } else { "uncloak" },
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&value as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            ),
        );
        if cloaked {
            dwm_result("cloak flush", DwmFlush());
        }
    }
}

#[cfg(windows)]
fn paint_client(hwnd_bits: isize) {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{FillRect, GdiFlush, GetDC, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    let hwnd = HWND(hwnd_bits as *mut c_void);
    let canvas = CANVAS_COLOR.load(Ordering::Acquire);
    let Some(brush) = canvas_brush_for(canvas) else {
        return;
    };
    // SAFETY: `hwnd` is the live window. The DC is released before return.
    // The window is still cloaked, so this canvas is what DWM shows on uncloak.
    unsafe {
        let hdc = GetDC(Some(hwnd));
        if !hdc.is_invalid() {
            let mut rect = windows::Win32::Foundation::RECT::default();
            if GetClientRect(hwnd, &mut rect).is_ok() {
                let painted = FillRect(hdc, &rect, brush) != 0;
                if painted && ENTRY_WINDOW.load(Ordering::Acquire) == hwnd_bits {
                    paint_startup_mark(hwnd, hdc, rect, canvas);
                    let _ = GdiFlush();
                }
                crate::trace::detail("paint", || format!("filled={painted}"));
            }
            let _ = ReleaseDC(Some(hwnd), hdc);
        }
    }
}

#[cfg(windows)]
fn paint_startup_mark(
    hwnd: windows::Win32::Foundation::HWND,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: windows::Win32::Foundation::RECT,
    canvas: u32,
) {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, SetDIBitsToDevice,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;

    // SAFETY: the native window is still live on this thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let size = ((48 * dpi + 48) / 96) as i32;
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    if size > width || size > height {
        return;
    }

    // COLORREF is 0x00BBGGRR; a 32-bit RGB DIB expects 0x00RRGGBB.
    let channel = |shift| (canvas >> shift) & 255_u32;
    let ink = if STARTUP_DARK.load(std::sync::atomic::Ordering::Acquire) {
        208
    } else {
        63
    };
    let coverage = startup_mark_coverage(size as u32);
    let pixels: Vec<u32> = coverage
        .iter()
        .map(|&alpha| {
            let alpha = u32::from(alpha);
            let blend = |bg: u32| (ink * alpha + bg * (255 - alpha) + 127) / 255;
            (blend(channel(0)) << 16) | (blend(channel(8)) << 8) | blend(channel(16))
        })
        .collect();

    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the live client DC and the top-down buffer have matching physical
    // dimensions; GDI copies the pixels without scaling them.
    unsafe {
        let lines = SetDIBitsToDevice(
            hdc,
            rect.left + (width - size) / 2,
            rect.top + (height - size) / 2,
            size as u32,
            size as u32,
            0,
            0,
            0,
            size as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
        crate::trace::detail("startup mark", || {
            format!("size_px={size} scanlines={lines}")
        });
    }
}

#[cfg(windows)]
fn startup_mark_coverage(size: u32) -> std::borrow::Cow<'static, [u8]> {
    use image::{GrayImage, ImageBuffer, Luma, imageops};
    use std::sync::OnceLock;

    const EDGE: u32 = 192;
    // Alpha-only supersample of assets/icon/folio-mark.svg (no rounded plate).
    const ALPHA: &[u8; (EDGE * EDGE) as usize] =
        include_bytes!("../../../assets/icon/folio-mark-192.a8");
    static FIRST_SIZE: OnceLock<GrayImage> = OnceLock::new();

    let rasterize = || {
        let mask = ImageBuffer::<Luma<u8>, &[u8]>::from_raw(EDGE, EDGE, ALPHA.as_slice())
            .expect("startup mark has exactly EDGE squared pixels");
        imageops::resize(&mask, size, size, imageops::FilterType::Triangle)
    };
    // The system can erase the first window more than once before GPU handoff.
    let cached = FIRST_SIZE.get_or_init(rasterize);
    if cached.width() == size {
        std::borrow::Cow::Borrowed(cached.as_raw())
    } else {
        std::borrow::Cow::Owned(rasterize().into_raw())
    }
}

#[cfg(windows)]
fn shape_hwnd(
    hwnd_bits: isize,
    border_color: u32,
    canvas_color: u32,
    dark: bool,
    process_entry: bool,
) {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};

    let hwnd = HWND(hwnd_bits as *mut c_void);
    let dark_mode = u32::from(dark);

    CANVAS_COLOR.store(canvas_color, Ordering::Release);
    APP_BORDER_COLOR.store(border_color, Ordering::Release);
    STARTUP_DARK.store(dark, Ordering::Release);
    install_frame_subclass(hwnd);
    if process_entry {
        crate::instance::set_window_handle(hwnd.0 as isize);
    }

    // SAFETY: `hwnd` is the live window just created by winit, or the one Iced
    // passed into `shape_window`.
    unsafe {
        if let Some(brush) = canvas_brush_for(canvas_color) {
            let _ = SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
        }
        dwm_result(
            "dark mode",
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_mode as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            ),
        );
        apply_frame_border(hwnd);
    }
}

#[cfg(windows)]
fn apply_frame_border(hwnd: windows::Win32::Foundation::HWND) {
    use std::sync::atomic::Ordering;

    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};

    let color = effective_window_border(APP_BORDER_COLOR.load(Ordering::Acquire));
    // SAFETY: `hwnd` is the live window, and `color` is a COLORREF dword.
    unsafe {
        dwm_result(
            "border color",
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            ),
        );
    }
}

#[cfg(windows)]
fn effective_window_border(app_border: u32) -> u32 {
    use windows::core::w;

    border_color_with_accent(app_border, dwm_dword(w!("ColorPrevalence")))
}

#[cfg(windows)]
fn dwm_dword(name: windows::core::PCWSTR) -> Option<u32> {
    use std::ffi::c_void;

    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut value = 0_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` is a stack dword matching `size` and `RRF_RT_REG_DWORD`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast::<c_void>()),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

#[cfg(target_os = "macos")]
pub(crate) fn set_window_movable_task(target: window::Id, movable: bool) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(move |id| window::run(id, move |w| macos::set_movable(w, movable)))
        .discard()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_window_movable_task(_target: window::Id, _movable: bool) -> Task<Message> {
    Task::none()
}

#[cfg(target_os = "macos")]
pub(crate) fn toggle_maximize_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target).then(|id| window::run(id, macos::toggle_zoom_programmatic).discard())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn toggle_maximize_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(window::toggle_maximize::<Message>)
        .discard()
}

#[cfg(target_os = "macos")]
pub(crate) fn activate_foreground_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target).then(|id| {
        window::run(id, macos::activate_foreground)
            .discard()
            .chain(window::gain_focus(id))
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn activate_foreground_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target).then(|id| {
        window::run(id, raise_to_front)
            .discard()
            .chain(window::gain_focus(id))
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn enter_macos_presentation_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(|id| window::run(id, macos::enter_presentation))
        .discard()
}

#[cfg(target_os = "macos")]
pub(crate) fn exit_macos_presentation_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(|id| window::run(id, macos::exit_presentation))
        .discard()
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_cursor_position(window: &dyn window::Window) -> Option<iced::Point> {
    macos::cursor_position(window)
}

/// Custom DPI-aware vector cursors rendered on Windows (replicating VectorCraft's
/// open-center crosshair, freehand badges, and Illustrator selection arrows).
/// On non-Windows platforms, callers rely on standard `iced::mouse::Interaction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub(crate) enum CustomCursor {
    #[default]
    None = 0,
    Grabbing = 1,
    /// Four crisp arms around an open center gap (no center dot) for Rect/Ellipse/Line/Arrow & active drawing.
    OpenCrosshair = 2,
    /// VectorCraft `PencilNew`: open crosshair + star badge (Freehand ready to draw).
    PencilNew = 3,
    /// VectorCraft `PencilStraight`: open crosshair + horizontal bar badge (Freehand + Shift straight line).
    PencilStraight = 4,
    /// Open crosshair + speech-bubble badge (Bubble tool ready to place).
    BubbleCrosshair = 5,
    /// VectorCraft `Arrow`: solid black pointer arrow with crisp white outline (temporary Ctrl/Cmd Select).
    SelectionArrow = 6,
    /// VectorCraft `SelectionMove`: pointer arrow + small square move badge (hovering movable annotation).
    SelectionMove = 7,
    /// Selection arrow + `+` badge (Alt-dragging/copying an annotation).
    SelectionCopy = 8,
    /// VectorCraft `TypeWidget`: pointer arrow + `T` badge (hovering Point↔Area conversion circle).
    TypeWidget = 9,
    /// Pointing hand + `+` badge (Alt-dragging/cloning a page thumbnail).
    PointerCopy = 10,
    /// Figma-style curved double-arrow rotate cursor for the top-left corner.
    RotateTopLeft = 11,
    /// Figma-style curved double-arrow rotate cursor for the top-right corner.
    RotateTopRight = 12,
    /// Figma-style curved double-arrow rotate cursor for the bottom-right corner.
    RotateBottomRight = 13,
    /// Figma-style curved double-arrow rotate cursor for the bottom-left corner.
    RotateBottomLeft = 14,
    /// Dashed vertical rectangle cursor for freehand translucent highlight brush over non-text areas.
    HighlightBrush = 15,
}

impl CustomCursor {
    #[cfg(any(windows, all(target_os = "macos", not(test))))]
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Grabbing,
            2 => Self::OpenCrosshair,
            3 => Self::PencilNew,
            4 => Self::PencilStraight,
            5 => Self::BubbleCrosshair,
            6 => Self::SelectionArrow,
            7 => Self::SelectionMove,
            8 => Self::SelectionCopy,
            9 => Self::TypeWidget,
            10 => Self::PointerCopy,
            11 => Self::RotateTopLeft,
            12 => Self::RotateTopRight,
            13 => Self::RotateBottomRight,
            14 => Self::RotateBottomLeft,
            15 => Self::HighlightBrush,
            _ => Self::None,
        }
    }

    #[cfg(target_os = "macos")]
    fn macos_custom(self) -> bool {
        matches!(
            self,
            Self::RotateTopLeft
                | Self::RotateTopRight
                | Self::RotateBottomRight
                | Self::RotateBottomLeft
                | Self::PencilNew
                | Self::PencilStraight
                | Self::HighlightBrush
        )
    }

    /// SVG markup and hotspot in 32×32 viewBox coordinates.
    #[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
    fn spec(self) -> Option<(&'static [u8], (f32, f32))> {
        match self {
            Self::None => None,
            Self::Grabbing => Some((GRABBING_CURSOR_SVG, (16.0, 16.0))),
            Self::OpenCrosshair => Some((OPEN_CROSSHAIR_SVG, (16.0, 16.0))),
            Self::PencilNew => Some((PENCIL_NEW_SVG, (4.5, 27.5))),
            Self::PencilStraight => Some((PENCIL_STRAIGHT_SVG, (4.5, 27.5))),
            Self::BubbleCrosshair => Some((BUBBLE_CROSSHAIR_SVG, (16.0, 16.0))),
            Self::SelectionArrow => Some((SELECTION_ARROW_SVG, (5.0, 3.0))),
            Self::SelectionMove => Some((SELECTION_MOVE_SVG, (5.0, 3.0))),
            Self::SelectionCopy => Some((SELECTION_COPY_SVG, (5.0, 3.0))),
            Self::TypeWidget => Some((TYPE_WIDGET_SVG, (5.0, 3.0))),
            Self::PointerCopy => Some((POINTER_COPY_SVG, (11.5, 4.0))),
            Self::RotateTopLeft => Some((ROTATE_TL_SVG, (16.0, 16.0))),
            Self::RotateTopRight => Some((ROTATE_TR_SVG, (16.0, 16.0))),
            Self::RotateBottomRight => Some((ROTATE_BR_SVG, (16.0, 16.0))),
            Self::RotateBottomLeft => Some((ROTATE_BL_SVG, (16.0, 16.0))),
            Self::HighlightBrush => Some((HIGHLIGHT_BRUSH_SVG, (16.0, 16.0))),
        }
    }
}

#[cfg(windows)]
const WM_APP_SYNC_CURSOR: u32 = 0x8000 + 1;
#[cfg(windows)]
const FRAME_SUBCLASS_ID: usize = 1;
#[cfg(windows)]
const RESIZE_EDGE: f32 = 6.0;
#[cfg(windows)]
const RESIZE_CORNER: f32 = 18.0;
#[cfg(windows)]
static FRAME_SUBCLASS_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static GRABBING_CURSOR_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static TOOL_CURSOR_ACTIVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(windows)]
static PENDING_TOOL_CURSOR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(windows)]
static CANVAS_COLOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
static APP_BORDER_COLOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
static CANVAS_BRUSHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<u32, isize>>,
> = std::sync::LazyLock::new(Default::default);

/// Closed-fist grabbing hand cursor for Windows middle-button panning.
/// Win32's built-in cursor table lacks a grabbing hand (winit maps Grabbing
/// to IDC_SIZEALL), so we rasterise a crisp DPI-aware cursor matching the
/// system cursor metric.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const GRABBING_CURSOR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M10.0 14.8 V11.4 C10.0 9.9 11.0 9.0 12.0 9.0 C12.8 9.0 13.3 9.4 13.6 9.9 C13.9 8.9 14.7 8.3 15.5 8.3 C16.4 8.3 17.0 8.9 17.2 9.6 C17.6 8.9 18.2 8.6 19.0 8.6 C19.9 8.6 20.5 9.2 20.7 10.2 C21.1 9.8 21.6 9.6 22.1 9.6 C23.2 9.6 24.0 10.5 24.0 11.8 V18.2 C24.0 22.3 21.1 25.0 16.8 25.0 C13.2 25.0 10.6 23.2 8.9 20.4 L6.9 17.1 C6.2 15.9 6.6 14.4 7.7 13.8 C8.6 13.3 9.5 13.8 10.0 14.8 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0, 1.2)"/>
  <path d="M10.0 14.8 V11.4 C10.0 9.9 11.0 9.0 12.0 9.0 C12.8 9.0 13.3 9.4 13.6 9.9 C13.9 8.9 14.7 8.3 15.5 8.3 C16.4 8.3 17.0 8.9 17.2 9.6 C17.6 8.9 18.2 8.6 19.0 8.6 C19.9 8.6 20.5 9.2 20.7 10.2 C21.1 9.8 21.6 9.6 22.1 9.6 C23.2 9.6 24.0 10.5 24.0 11.8 V18.2 C24.0 22.3 21.1 25.0 16.8 25.0 C13.2 25.0 10.6 23.2 8.9 20.4 L6.9 17.1 C6.2 15.9 6.6 14.4 7.7 13.8 C8.6 13.3 9.5 13.8 10.0 14.8 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"/>
  <path d="M10.0 14.8 V16.8 M13.6 9.9 V14.9 M17.2 9.6 V14.9 M20.7 10.2 V15.1"
        fill="none" stroke="#111111" stroke-width="1.5" stroke-linecap="round"/>
</svg>"##;

/// VectorCraft `Crosshair`: four arms around an open center gap, no center dot.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const OPEN_CROSSHAIR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none" stroke-linecap="butt">
  <path d="M16 4 V13 M16 19 V28 M4 16 H13 M19 16 H28" stroke="#FFFFFF" stroke-width="4.0"/>
  <path d="M16 5 V12 M16 20 V27 M5 16 H12 M20 16 H27" stroke="#111111" stroke-width="2.0"/>
</svg>"##;

/// Sleek slanted stylus/pen cursor with crisp white halo and hotspot at the nib tip `(4.5, 27.5)`.
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const PENCIL_NEW_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none" stroke-linecap="round" stroke-linejoin="round">
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#000000" fill-opacity="0.18" transform="translate(0.7, 1.1)"/>
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#FFFFFF" stroke="#FFFFFF" stroke-width="3.6"/>
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.65"/>
  <path d="M18.6 8.2 L23.8 13.4" stroke="#111111" stroke-width="1.5"/>
  <path d="M7.2 19.6 L12.4 24.8" stroke="#111111" stroke-width="1.35"/>
  <path d="M4.5 27.5 L6.1 22.8 L9.2 25.9 Z" fill="#111111"/>
</svg>"##;

/// Sleek pen cursor + horizontal level-line badge when holding Shift to draw a straight line.
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const PENCIL_STRAIGHT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none" stroke-linecap="round" stroke-linejoin="round">
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#000000" fill-opacity="0.18" transform="translate(0.7, 1.1)"/>
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#FFFFFF" stroke="#FFFFFF" stroke-width="3.6"/>
  <path d="M4.5 27.5 L7.2 19.6 L21.4 5.4 C22.5 4.3 24.3 4.3 25.4 5.4 L26.6 6.6 C27.7 7.7 27.7 9.5 26.6 10.6 L12.4 24.8 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.65"/>
  <path d="M18.6 8.2 L23.8 13.4" stroke="#111111" stroke-width="1.5"/>
  <path d="M7.2 19.6 L12.4 24.8" stroke="#111111" stroke-width="1.35"/>
  <path d="M4.5 27.5 L6.1 22.8 L9.2 25.9 Z" fill="#111111"/>
  <path d="M19.5 26.5 H28.5" stroke="#FFFFFF" stroke-width="3.8"/>
  <path d="M19.5 26.5 H28.5" stroke="#111111" stroke-width="1.8"/>
</svg>"##;

/// Dashed vertical rectangle cursor indicating a translucent highlighter brush over non-text areas.
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const HIGHLIGHT_BRUSH_SVG: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none">
  <rect x="11.5" y="5.5" width="9.0" height="21.0" rx="1.4"
        fill="#FFFFFF" fill-opacity="0.18"
        stroke="#FFFFFF" stroke-width="3.2" stroke-dasharray="3.0 2.2"/>
  <rect x="11.5" y="5.5" width="9.0" height="21.0" rx="1.4"
        stroke="#111111" stroke-width="1.2" stroke-dasharray="3.0 2.2"/>
</svg>"##;

/// Open crosshair + compact speech-bubble badge in VectorCraft `marked(Crosshair, icon)` style.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const BUBBLE_CROSSHAIR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none" stroke-linecap="butt" stroke-linejoin="round">
  <path d="M16 4 V13 M16 19 V28 M4 16 H13 M19 16 H28" stroke="#FFFFFF" stroke-width="4.0"/>
  <path d="M16 5 V12 M16 20 V27 M5 16 H12 M20 16 H27" stroke="#111111" stroke-width="2.0"/>
  <path d="M20.5 21.8 C20.5 20.6 21.5 19.8 22.8 19.8 H27.2 C28.5 19.8 29.5 20.6 29.5 21.8 V25.0 C29.5 26.2 28.5 27.0 27.2 27.0 H23.8 L21.2 29.2 V26.9 C20.8 26.5 20.5 25.8 20.5 25.0 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.5" stroke-linecap="round"/>
</svg>"##;

/// VectorCraft `Arrow`: solid black Illustrator selection pointer with crisp white halo.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SELECTION_ARROW_SVG: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0.7, 1.1)"/>
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#111111" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/>
</svg>"##;

/// VectorCraft `SelectionMove`: solid selection arrow + small filled square badge.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SELECTION_MOVE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0.7, 1.1)"/>
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#111111" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/>
  <rect x="17.2" y="19.8" width="6.2" height="6.2" rx="0.8"
        fill="#111111" stroke="#FFFFFF" stroke-width="1.6"/>
</svg>"##;

/// Selection arrow + crisp `+` badge (Alt-dragging/copying an annotation).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SELECTION_COPY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0.7, 1.1)"/>
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#111111" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/>
  <path d="M21.5 19.8 V27.2 M17.8 23.5 H25.2" fill="none" stroke="#FFFFFF" stroke-width="3.8" stroke-linecap="round"/>
  <path d="M21.5 19.8 V27.2 M17.8 23.5 H25.2" fill="none" stroke="#111111" stroke-width="1.85" stroke-linecap="round"/>
</svg>"##;

/// VectorCraft `TypeWidget`: solid selection arrow + crisp `T` badge.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const TYPE_WIDGET_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0.7, 1.1)"/>
  <path d="M5.0 3.0 L5.0 21.5 L9.8 17.1 L16.8 17.1 Z"
        fill="#111111" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/>
  <path d="M18.0 20.5 H26.0 M22.0 20.5 V28.0" fill="none" stroke="#FFFFFF" stroke-width="3.6" stroke-linecap="round"/>
  <path d="M18.0 20.5 H26.0 M22.0 20.5 V28.0" fill="none" stroke="#111111" stroke-width="1.7" stroke-linecap="round"/>
</svg>"##;

/// Pointing hand + crisp `+` badge (Alt-dragging/cloning a page thumbnail).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const POINTER_COPY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M9.8 14.5 V5.6 C9.8 4.4 10.6 3.6 11.6 3.6 C12.6 3.6 13.4 4.4 13.4 5.6 V11.4 C13.8 10.7 14.4 10.3 15.2 10.3 C16.0 10.3 16.6 10.8 16.9 11.5 C17.3 10.9 17.9 10.6 18.6 10.6 C19.5 10.6 20.1 11.2 20.3 12.1 C20.7 11.7 21.2 11.5 21.7 11.5 C22.7 11.5 23.4 12.3 23.4 13.5 V18.5 C23.4 22.0 20.8 24.4 16.8 24.4 C13.4 24.4 10.9 22.8 9.2 20.1 L7.1 16.9 C6.4 15.8 6.8 14.4 7.8 13.8 C8.6 13.4 9.4 13.7 9.8 14.5 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0, 1.1)"/>
  <path d="M9.8 14.5 V5.6 C9.8 4.4 10.6 3.6 11.6 3.6 C12.6 3.6 13.4 4.4 13.4 5.6 V11.4 C13.8 10.7 14.4 10.3 15.2 10.3 C16.0 10.3 16.6 10.8 16.9 11.5 C17.3 10.9 17.9 10.6 18.6 10.6 C19.5 10.6 20.1 11.2 20.3 12.1 C20.7 11.7 21.2 11.5 21.7 11.5 C22.7 11.5 23.4 12.3 23.4 13.5 V18.5 C23.4 22.0 20.8 24.4 16.8 24.4 C13.4 24.4 10.9 22.8 9.2 20.1 L7.1 16.9 C6.4 15.8 6.8 14.4 7.8 13.8 C8.6 13.4 9.4 13.7 9.8 14.5 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.65" stroke-linejoin="round" stroke-linecap="round"/>
  <path d="M13.4 11.4 V15.2 M16.9 11.5 V15.2 M20.3 12.1 V15.4"
        fill="none" stroke="#111111" stroke-width="1.4" stroke-linecap="round"/>
  <path d="M24.2 20.6 V28.0 M20.5 24.3 H27.9" fill="none" stroke="#FFFFFF" stroke-width="3.8" stroke-linecap="round"/>
  <path d="M24.2 20.6 V28.0 M20.5 24.3 H27.9" fill="none" stroke="#111111" stroke-width="1.85" stroke-linecap="round"/>
</svg>"##;

/// Figma-style curved double-headed rotate cursor (top-left quadrant).
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const ROTATE_TL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <g>
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#FFFFFF" stroke-width="4.4" stroke-linecap="round"/>
    <path d="M6.4 18.8 L9.5 24.4 L12.6 18.8 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M18.8 6.4 L24.4 9.5 L18.8 12.6 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#111111" stroke-width="2.0" stroke-linecap="round"/>
    <path d="M6.6 19.0 L9.5 24.2 L12.4 19.0 Z" fill="#111111"/>
    <path d="M19.0 6.6 L24.2 9.5 L19.0 12.4 Z" fill="#111111"/>
  </g>
</svg>"##;

/// Figma-style curved double-headed rotate cursor (top-right quadrant).
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const ROTATE_TR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <g transform="rotate(90 16 16)">
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#FFFFFF" stroke-width="4.4" stroke-linecap="round"/>
    <path d="M6.4 18.8 L9.5 24.4 L12.6 18.8 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M18.8 6.4 L24.4 9.5 L18.8 12.6 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#111111" stroke-width="2.0" stroke-linecap="round"/>
    <path d="M6.6 19.0 L9.5 24.2 L12.4 19.0 Z" fill="#111111"/>
    <path d="M19.0 6.6 L24.2 9.5 L19.0 12.4 Z" fill="#111111"/>
  </g>
</svg>"##;

/// Figma-style curved double-headed rotate cursor (bottom-right quadrant).
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const ROTATE_BR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <g transform="rotate(180 16 16)">
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#FFFFFF" stroke-width="4.4" stroke-linecap="round"/>
    <path d="M6.4 18.8 L9.5 24.4 L12.6 18.8 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M18.8 6.4 L24.4 9.5 L18.8 12.6 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#111111" stroke-width="2.0" stroke-linecap="round"/>
    <path d="M6.6 19.0 L9.5 24.2 L12.4 19.0 Z" fill="#111111"/>
    <path d="M19.0 6.6 L24.2 9.5 L19.0 12.4 Z" fill="#111111"/>
  </g>
</svg>"##;

/// Figma-style curved double-headed rotate cursor (bottom-left quadrant).
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
const ROTATE_BL_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <g transform="rotate(270 16 16)">
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#FFFFFF" stroke-width="4.4" stroke-linecap="round"/>
    <path d="M6.4 18.8 L9.5 24.4 L12.6 18.8 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M18.8 6.4 L24.4 9.5 L18.8 12.6 Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="2.0" stroke-linejoin="round"/>
    <path d="M9.5 19.8 A10.8 10.8 0 0 1 19.8 9.5" fill="none" stroke="#111111" stroke-width="2.0" stroke-linecap="round"/>
    <path d="M6.6 19.0 L9.5 24.2 L12.4 19.0 Z" fill="#111111"/>
    <path d="M19.0 6.6 L24.2 9.5 L19.0 12.4 Z" fill="#111111"/>
  </g>
</svg>"##;

#[cfg(target_os = "macos")]
static MACOS_PENDING_CURSOR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(all(target_os = "macos", not(test)))]
static MACOS_ACTIVE_CURSOR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(all(target_os = "macos", not(test)))]
static MACOS_CURSORS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u8, usize>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(all(target_os = "macos", not(test)))]
fn macos_cursor_for(cursor: CustomCursor) -> Option<*mut objc2::runtime::AnyObject> {
    use std::ffi::c_void;

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};

    use self::macos::{CGPoint, CGSize};

    let mut cache = MACOS_CURSORS.lock().ok()?;
    let key = cursor as u8;
    if let Some(&ptr) = cache.get(&key) {
        return Some(ptr as *mut AnyObject);
    }

    let (_, (hx, hy)) = cursor.spec()?;
    let pixmap = rasterize_custom_cursor(cursor, 64)?;
    let png = pixmap.encode_png().ok()?;

    let nsdata_cls = AnyClass::get(c"NSData")?;
    let nsimage_cls = AnyClass::get(c"NSImage")?;
    let nscursor_cls = AnyClass::get(c"NSCursor")?;

    unsafe {
        let data: *mut AnyObject = msg_send![
            nsdata_cls,
            dataWithBytes: png.as_ptr().cast::<c_void>(),
            length: png.len()
        ];
        if data.is_null() {
            return None;
        }
        let img_alloc: *mut AnyObject = msg_send![nsimage_cls, alloc];
        let img: *mut AnyObject = msg_send![img_alloc, initWithData: data];
        if img.is_null() {
            return None;
        }
        let pt_size = CGSize {
            width: 24.0,
            height: 24.0,
        };
        let _: () = msg_send![img, setSize: pt_size];
        let hotspot = CGPoint {
            x: f64::from(hx) * (24.0 / 32.0),
            y: f64::from(hy) * (24.0 / 32.0),
        };
        let cur_alloc: *mut AnyObject = msg_send![nscursor_cls, alloc];
        let cur: *mut AnyObject = msg_send![cur_alloc, initWithImage: img, hotSpot: hotspot];
        let _: () = msg_send![img, release];
        if cur.is_null() {
            return None;
        }
        cache.insert(key, cur as usize);
        Some(cur)
    }
}

#[cfg(all(target_os = "macos", not(test)))]
unsafe extern "C" fn macos_apply_active_cursor(_ctx: *mut std::ffi::c_void) {
    use std::sync::atomic::Ordering;

    use objc2::msg_send;

    let raw = MACOS_ACTIVE_CURSOR.load(Ordering::Acquire);
    let cursor = CustomCursor::from_u8(raw);
    if cursor.macos_custom()
        && let Some(cur) = macos_cursor_for(cursor)
    {
        unsafe {
            let _: () = msg_send![cur, set];
        }
    }
}

#[cfg(windows)]
static CUSTOM_CURSORS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<(CustomCursor, u32), isize>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn set_grabbing_cursor(active: bool) {
    #[cfg(windows)]
    GRABBING_CURSOR_ACTIVE.store(active, std::sync::atomic::Ordering::Release);
    #[cfg(not(windows))]
    let _ = active;
}

/// Resets the per-pass tool cursor accumulator before widget `mouse_interaction` traversal.
pub(crate) fn begin_cursor_pass() {
    #[cfg(windows)]
    PENDING_TOOL_CURSOR.store(
        CustomCursor::None as u8,
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(target_os = "macos")]
    MACOS_PENDING_CURSOR.store(
        CustomCursor::None as u8,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Records the desired custom tool cursor during `Viewer::mouse_interaction`.
pub(crate) fn request_tool_cursor(cursor: CustomCursor) {
    #[cfg(windows)]
    PENDING_TOOL_CURSOR.store(cursor as u8, std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    if cursor.macos_custom() {
        MACOS_PENDING_CURSOR.store(cursor as u8, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = cursor;
}

/// Commits the resolved tool cursor after `mouse_interaction` traversal and posts
/// a non-blocking cursor sync message whenever the custom cursor changed.
pub(crate) fn end_cursor_pass() {
    #[cfg(all(windows, not(test)))]
    {
        use std::ffi::c_void;
        use std::sync::atomic::Ordering;

        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

        let next = PENDING_TOOL_CURSOR.load(Ordering::Relaxed);
        let prev = TOOL_CURSOR_ACTIVE.swap(next, Ordering::AcqRel);
        if prev != next {
            let raw = FRAME_SUBCLASS_HWND.load(Ordering::Acquire);
            if raw != 0 {
                let hwnd = HWND(raw as *mut c_void);
                // SAFETY: `hwnd` is the live subclassed window handle (cleared on WM_NCDESTROY).
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_SYNC_CURSOR, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        use std::ffi::c_void;
        use std::sync::atomic::Ordering;

        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};

        unsafe extern "C" {
            static _dispatch_main_q: c_void;
            fn dispatch_async_f(
                queue: *const c_void,
                context: *mut c_void,
                work: unsafe extern "C" fn(*mut c_void),
            );
        }

        let next_raw = MACOS_PENDING_CURSOR.load(Ordering::Relaxed);
        let prev_raw = MACOS_ACTIVE_CURSOR.swap(next_raw, Ordering::AcqRel);
        let next = CustomCursor::from_u8(next_raw);
        if next.macos_custom() {
            unsafe {
                dispatch_async_f(
                    std::ptr::addr_of!(_dispatch_main_q),
                    std::ptr::null_mut(),
                    macos_apply_active_cursor,
                );
            }
        } else if prev_raw != 0
            && let Some(cls) = AnyClass::get(c"NSCursor")
        {
            unsafe {
                let arrow: *mut AnyObject = msg_send![cls, arrowCursor];
                if !arrow.is_null() {
                    let _: () = msg_send![arrow, set];
                }
            }
        }
    }
}

#[cfg(windows)]
fn active_custom_cursor() -> CustomCursor {
    use std::sync::atomic::Ordering;

    if GRABBING_CURSOR_ACTIVE.load(Ordering::Acquire) {
        CustomCursor::Grabbing
    } else {
        CustomCursor::from_u8(TOOL_CURSOR_ACTIVE.load(Ordering::Acquire))
    }
}

pub(crate) fn maximize_on_boot_task(target: window::Id) -> Task<Message> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        Task::done(target)
            .then(|id| window::run(id, macos::maximize_if_needed))
            .discard()
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        if cfg!(test) {
            return Task::none();
        }
        Task::done(target)
            .then(|id| window::maximize::<Message>(id, true))
            .discard()
    }
}

pub(crate) fn drag_window_task(target: window::Id) -> Task<Message> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        Task::done(target)
            .then(|id| window::run(id, macos::drag_window))
            .discard()
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        Task::done(target).then(window::drag::<Message>).discard()
    }
}

pub(crate) fn apply_grabbing_cursor_task(_target: window::Id) -> Task<Message> {
    #[cfg(all(windows, not(test)))]
    {
        Task::done(_target)
            .then(|id| window::run(id, apply_grabbing_cursor))
            .discard()
    }
    #[cfg(not(all(windows, not(test))))]
    {
        Task::none()
    }
}

#[cfg(all(windows, not(test)))]
fn apply_grabbing_cursor(window: &dyn window::Window) {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::SetCursor;

    if !GRABBING_CURSOR_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let hwnd = HWND(window_handle(window) as *mut c_void);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if let Some(cursor) = custom_cursor_for_dpi(CustomCursor::Grabbing, dpi) {
        // SAFETY: `cursor` is a valid cached HCURSOR created by `CreateIconIndirect`.
        unsafe {
            SetCursor(Some(cursor));
        }
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn rasterize_custom_cursor(
    cursor: CustomCursor,
    pixels: u32,
) -> Option<resvg::tiny_skia::Pixmap> {
    let (svg, _) = cursor.spec()?;
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels)?;
    let scale = pixels as f32 / 32.0;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

#[cfg(windows)]
fn custom_cursor_for_dpi(
    cursor_kind: CustomCursor,
    dpi: u32,
) -> Option<windows::Win32::UI::WindowsAndMessaging::HCURSOR> {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject,
    };
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, HCURSOR, ICONINFO, SM_CXCURSOR,
    };

    let (_, (hx, hy)) = cursor_kind.spec()?;
    let dpi = if dpi == 0 { 96 } else { dpi };
    let size = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) }.clamp(24, 128) as u32;

    let mut cache = CUSTOM_CURSORS.lock().ok()?;
    if let Some(&raw) = cache.get(&(cursor_kind, size)) {
        return Some(HCURSOR(raw as *mut c_void));
    }

    let pixmap = rasterize_custom_cursor(cursor_kind, size)?;
    let rgba = pixmap.data();
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size as i32,
        biHeight: -(size as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let info = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };

    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` describes a valid top-down 32-bit BGRA DIB section.
    let color_bmp =
        unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        unsafe {
            let _ = DeleteObject(color_bmp.into());
        }
        return None;
    }

    // `tiny_skia::Pixmap` stores premultiplied RGBA; Win32 alpha cursors expect premultiplied BGRA.
    let byte_len = (size * size * 4) as usize;
    // SAFETY: `CreateDIBSection` allocated `size * size * 4` writable bytes at `bits`.
    let dst = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), byte_len) };
    for (src_px, dst_px) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0)
    {
        dst_px[0] = src_px[2];
        dst_px[1] = src_px[1];
        dst_px[2] = src_px[0];
        dst_px[3] = src_px[3];
    }

    // All-zero 1-bit mask delegates transparency fully to the 32-bit alpha channel.
    let mask_stride = size.div_ceil(16) * 2;
    let mask_bytes = vec![0_u8; (mask_stride * size) as usize];
    // SAFETY: `mask_bytes` has at least `mask_stride * size` bytes for a 1-bpp monochrome bitmap.
    let mask_bmp = unsafe {
        CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(mask_bytes.as_ptr().cast()),
        )
    };
    if mask_bmp.is_invalid() {
        unsafe {
            let _ = DeleteObject(color_bmp.into());
        }
        return None;
    }

    let scale = size as f32 / 32.0;
    let x_hotspot = (hx * scale).round().clamp(0.0, (size - 1) as f32) as u32;
    let y_hotspot = (hy * scale).round().clamp(0.0, (size - 1) as f32) as u32;
    let icon_info = ICONINFO {
        fIcon: false.into(),
        xHotspot: x_hotspot,
        yHotspot: y_hotspot,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    // SAFETY: both bitmaps are valid and will be released right after `CreateIconIndirect` copies them.
    let created = unsafe { CreateIconIndirect(&icon_info) };
    unsafe {
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
    }
    let icon = created.ok()?;
    let cursor = HCURSOR(icon.0);
    cache.insert((cursor_kind, size), cursor.0 as isize);
    Some(cursor)
}

#[cfg(windows)]
const FRAME_PRESENTATION: windows::core::PCWSTR = windows::core::w!("FolioFlowFramePresentation");

#[cfg(windows)]
pub(crate) fn set_frame_resize_enabled(target: window::Id, enabled: bool) -> Task<Message> {
    window::run(target, move |window| {
        use windows::Win32::Foundation::{HANDLE, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};

        let hwnd = HWND(window_handle(window) as *mut std::ffi::c_void);
        // SAFETY: Iced supplied this live window on its owning UI thread.
        // The property is a boolean sentinel, never a dereferenced handle.
        unsafe {
            if enabled {
                let _ = RemovePropW(hwnd, FRAME_PRESENTATION);
            } else {
                let _ = SetPropW(hwnd, FRAME_PRESENTATION, Some(HANDLE(hwnd.0)));
            }
        }
    })
    .discard()
}

#[cfg(windows)]
fn install_frame_subclass(hwnd: windows::Win32::Foundation::HWND) {
    use std::sync::atomic::Ordering;
    use windows::Win32::UI::Shell::SetWindowSubclass;

    let handle = hwnd.0 as isize;
    if FRAME_SUBCLASS_HWND.load(Ordering::Acquire) == handle {
        return;
    }
    // SAFETY: the callback and subclass id are static, and the handle is live.
    let installed =
        unsafe { SetWindowSubclass(hwnd, Some(frame_subclass), FRAME_SUBCLASS_ID, 0) }.as_bool();
    crate::trace::detail("frame subclass", || format!("installed={installed}"));
    if installed {
        let _ =
            FRAME_SUBCLASS_HWND.compare_exchange(0, handle, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[cfg(windows)]
unsafe extern "system" fn frame_subclass(
    hwnd: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _subclass_id: usize,
    _reference_data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{LRESULT, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{FillRect, HDC};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetClientRect, GetCursorPos, GetPropW, GetWindowLongW, GetWindowRect, HTCLIENT,
        IsZoomed, NCCALCSIZE_PARAMS, RemovePropW, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor,
        SetWindowPos, WM_COPYDATA, WM_DPICHANGED, WM_DWMCOLORIZATIONCOLORCHANGED, WM_ERASEBKGND,
        WM_KILLFOCUS, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_SETCURSOR, WM_SETFOCUS,
        WM_SETTINGCHANGE, WindowFromPoint,
    };

    if message == WM_SETTINGCHANGE || message == WM_DWMCOLORIZATIONCOLORCHANGED {
        apply_frame_border(hwnd);
    }

    if message == WM_DPICHANGED {
        // The suggested rectangle belongs to the monitor which triggered this
        // DPI transition. Capture it before winit resizes/nudges the window:
        // querying GetWindowRect afterwards can select the previous monitor
        // when the new-DPI extent spills back across the shared edge.
        let suggested = (lparam.0 != 0).then(|| unsafe { *(lparam.0 as *const RECT) });
        let target = suggested.and_then(|r| dpi_target_monitor(hwnd, r, wparam.0 as u32 & 0xffff));
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        unsafe {
            let presenting = !GetPropW(hwnd, FRAME_PRESENTATION).is_invalid();
            if !IsZoomed(hwnd).as_bool()
                && !presenting
                && let Some((suggested, target, work)) = target
            {
                use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect};
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let on_target = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) == target;
                    if let Some(fit) = fit_dpi_window_rect(rect, suggested, work, on_target) {
                        // Respect the target monitor and Windows' suggested
                        // position; never clamp to the monitor picked from the
                        // *post*-resize rectangle.
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            fit.left,
                            fit.top,
                            fit.right - fit.left,
                            fit.bottom - fit.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
        return result;
    }

    if message == WM_ERASEBKGND {
        let hdc = HDC(wparam.0 as *mut c_void);
        let canvas = CANVAS_COLOR.load(Ordering::Acquire);
        if !hdc.0.is_null()
            && let Some(brush) = canvas_brush_for(canvas)
        {
            let mut rect = RECT::default();
            // SAFETY: `hwnd` and `hdc` are valid for the duration of `WM_ERASEBKGND`,
            // and `brush` is a cached process-lifetime solid GDI brush.
            unsafe {
                if GetClientRect(hwnd, &mut rect).is_ok() {
                    let painted = FillRect(hdc, &rect, brush) != 0;
                    if painted && ENTRY_WINDOW.load(Ordering::Acquire) == hwnd.0 as isize {
                        // Windows can erase again when the GPU surface is being
                        // attached. Keep both the background and mark until present.
                        paint_startup_mark(hwnd, hdc, rect, canvas);
                        crate::trace::mark("startup background repainted");
                    }
                    return LRESULT(1);
                }
            }
        }
    }

    if message == WM_NCCALCSIZE && wparam.0 != 0 {
        let params_ptr = lparam.0 as *mut NCCALCSIZE_PARAMS;
        if !params_ptr.is_null() {
            // SAFETY: Win32 guarantees `lparam` points to a valid `NCCALCSIZE_PARAMS`
            // whenever `wparam != 0` during `WM_NCCALCSIZE`.
            let proposed = unsafe { (*params_ptr).rgrc[0] };
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            let presenting = !unsafe { GetPropW(hwnd, FRAME_PRESENTATION) }.is_invalid();
            if presenting {
                // SAFETY: `hwnd` is the live subclassed window and `params_ptr` stays valid
                // for the duration of `WM_NCCALCSIZE`.
                let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
                let calculated = unsafe { (*params_ptr).rgrc[0] };
                if let Some(monitor_rect) = monitor_rect_for(&proposed)
                    && should_restore_fullscreen_client_rect(
                        presenting,
                        style,
                        proposed,
                        monitor_rect,
                        calculated,
                    )
                {
                    unsafe {
                        (*params_ptr).rgrc[0] = proposed;
                    }
                    return LRESULT(0);
                }
            }
            return result;
        }
    }

    if message == WM_COPYDATA {
        let copy_data = lparam.0 as *const COPYDATASTRUCT;
        if !copy_data.is_null() {
            // SAFETY: Win32 guarantees `lparam` points to a valid `COPYDATASTRUCT` during `WM_COPYDATA`.
            let copy_data = unsafe { &*copy_data };
            if copy_data.dwData == crate::instance::RAISE_WINDOW_MAGIC {
                restore_and_focus_window(hwnd);
                return LRESULT(1);
            }
            if copy_data.dwData == crate::instance::ACTIVATE_DOCUMENT_MAGIC
                && !copy_data.lpData.is_null()
                && copy_data.cbData > 0
                && copy_data.cbData <= 64 * 1024
            {
                // SAFETY: `lpData` is valid for `cbData` bytes for the duration of `WM_COPYDATA`.
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        copy_data.lpData.cast::<u8>(),
                        copy_data.cbData as usize,
                    )
                };
                if crate::instance::accept_activation(bytes) {
                    restore_and_focus_window(hwnd);
                    return LRESULT(1);
                }
                return LRESULT(0);
            }
        }
    }

    if message == WM_SETCURSOR && (lparam.0 as u32 & 0xffff) == HTCLIENT {
        let custom = active_custom_cursor();
        if custom != CustomCursor::None {
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            if let Some(cursor) = custom_cursor_for_dpi(custom, dpi) {
                // SAFETY: `cursor` is a valid cached HCURSOR created by `CreateIconIndirect`.
                unsafe {
                    SetCursor(Some(cursor));
                }
                return LRESULT(1);
            }
        }
    }

    if message == WM_APP_SYNC_CURSOR {
        let mut pt = POINT::default();
        // SAFETY: `hwnd` is the live subclassed window handle.
        if unsafe { GetCursorPos(&mut pt) }.is_ok() && unsafe { WindowFromPoint(pt) } == hwnd {
            let mut rect = RECT::default();
            let in_client = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() && {
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
                let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
                let presenting = !unsafe { GetPropW(hwnd, FRAME_PRESENTATION) }.is_invalid();
                frame_hit_test(rect, pt, scale, maximized, presenting) == HTCLIENT
            };
            if in_client {
                let custom = active_custom_cursor();
                if custom != CustomCursor::None {
                    let dpi = unsafe { GetDpiForWindow(hwnd) };
                    if let Some(cursor) = custom_cursor_for_dpi(custom, dpi) {
                        // SAFETY: `cursor` is a valid cached HCURSOR created by `CreateIconIndirect`.
                        unsafe {
                            SetCursor(Some(cursor));
                        }
                    }
                } else {
                    // Ask winit's default WM_SETCURSOR handler to restore its OS cursor immediately.
                    // SAFETY: standard WM_SETCURSOR forwarding on the live subclassed window.
                    unsafe {
                        let _ = DefSubclassProc(
                            hwnd,
                            WM_SETCURSOR,
                            windows::Win32::Foundation::WPARAM(hwnd.0 as usize),
                            windows::Win32::Foundation::LPARAM(HTCLIENT as isize),
                        );
                    }
                }
            }
        }
        return LRESULT(0);
    }

    if message == WM_KILLFOCUS {
        GRABBING_CURSOR_ACTIVE.store(false, Ordering::Release);
        TOOL_CURSOR_ACTIVE.store(CustomCursor::None as u8, Ordering::Release);
    }

    if message == WM_NCHITTEST {
        let mut rect = RECT::default();

        // SAFETY: the handle belongs to the subclassed window.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
            let packed = lparam.0 as u32;
            let point = POINT {
                x: (packed & 0xffff) as i16 as i32,
                y: ((packed >> 16) & 0xffff) as i16 as i32,
            };
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            let presenting = !unsafe { GetPropW(hwnd, FRAME_PRESENTATION) }.is_invalid();
            let hit = frame_hit_test(rect, point, scale, maximized, presenting);

            if hit != HTCLIENT {
                return LRESULT(hit as isize);
            }
        }
    }

    if message == WM_SETFOCUS {
        FRAME_SUBCLASS_HWND.store(hwnd.0 as isize, Ordering::Release);
    }

    if message == WM_NCDESTROY {
        // SAFETY: this is the last callback for the live HWND.
        let _ = unsafe { RemovePropW(hwnd, FRAME_PRESENTATION) };
        GRABBING_CURSOR_ACTIVE.store(false, Ordering::Release);
        TOOL_CURSOR_ACTIVE.store(CustomCursor::None as u8, Ordering::Release);
        let _ = FRAME_SUBCLASS_HWND.compare_exchange(
            hwnd.0 as isize,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    // SAFETY: this is the required fallback for a window subclass.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub(crate) fn raise_to_front(window: &dyn window::Window) {
    #[cfg(windows)]
    {
        let hwnd = windows::Win32::Foundation::HWND(window_handle(window) as *mut _);
        if !hwnd.0.is_null() {
            restore_and_focus_window(hwnd);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(windows)]
fn restore_and_focus_window(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GWL_EXSTYLE, GetWindowLongW, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic,
        SW_RESTORE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow,
        SetWindowPos, ShowWindow, WS_EX_TOPMOST,
    };

    // SAFETY: `hwnd` is the live subclassed window handle.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        if !SetForegroundWindow(hwnd).as_bool()
            && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
        {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = BringWindowToTop(hwnd);
    }
}

#[cfg(windows)]
pub(crate) fn frame_hit_test(
    rect: windows::Win32::Foundation::RECT,
    point: windows::Win32::Foundation::POINT,
    scale: f32,
    maximized: bool,
    presenting: bool,
) -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{
        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
        HTTOPRIGHT,
    };

    if maximized || presenting {
        return HTCLIENT;
    }

    let edge = (RESIZE_EDGE * scale).round().max(1.0) as i32;
    let corner = (RESIZE_CORNER * scale).round().max(edge as f32) as i32;
    let x = point.x - rect.left;
    let y = point.y - rect.top;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let left = x < edge;
    let right = x >= width - edge;
    let top = y < edge;
    let bottom = y >= height - edge;
    let top_corner = y < corner;
    let bottom_corner = y >= height - corner;
    let left_corner = x < corner;
    let right_corner = x >= width - corner;

    if left_corner && top_corner {
        HTTOPLEFT
    } else if right_corner && top_corner {
        HTTOPRIGHT
    } else if left_corner && bottom_corner {
        HTBOTTOMLEFT
    } else if right_corner && bottom_corner {
        HTBOTTOMRIGHT
    } else if left {
        HTLEFT
    } else if right {
        HTRIGHT
    } else if top {
        HTTOP
    } else if bottom {
        HTBOTTOM
    } else {
        HTCLIENT
    }
}

/// Resolve the DPI message's target from the suggested rect. If that
/// rect straddles displays and its majority monitor has the wrong DPI,
/// prefer the cursor monitor when that has the new DPI; this handles a
/// large titlebar window dragged to a smaller/higher-DPI external display.
#[cfg(windows)]
fn dpi_target_monitor(
    hwnd: windows::Win32::Foundation::HWND,
    suggested: windows::Win32::Foundation::RECT,
    dpi: u32,
) -> Option<(
    windows::Win32::Foundation::RECT,
    windows::Win32::Graphics::Gdi::HMONITOR,
    windows::Win32::Foundation::RECT,
)> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let matching_dpi = |monitor: HMONITOR| {
        let mut x = 0;
        let mut y = 0;
        !monitor.is_invalid()
            && unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() }
            && x == dpi
    };
    let suggested_monitor = unsafe { MonitorFromRect(&suggested, MONITOR_DEFAULTTONEAREST) };
    let current_monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    let target = if matching_dpi(suggested_monitor) {
        suggested_monitor
    } else if matching_dpi(current_monitor) {
        current_monitor
    } else {
        let mut cursor = POINT::default();
        let cursor_monitor = if unsafe { GetCursorPos(&mut cursor).is_ok() } {
            unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONULL) }
        } else {
            HMONITOR::default()
        };
        if matching_dpi(cursor_monitor) {
            cursor_monitor
        } else {
            suggested_monitor
        }
    };
    if target.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work: RECT = if unsafe { GetMonitorInfoW(target, &mut info).as_bool() } {
        info.rcWork
    } else {
        return None;
    };
    Some((suggested, target, work))
}

/// A correctly positioned, fitting window is left alone. If winit chose
/// the wrong monitor, use the DPI message's suggested origin; otherwise
/// preserve its post-DPI position (including its cursor-anchored drag bias).
#[cfg(windows)]
pub(crate) fn fit_dpi_window_rect(
    actual: windows::Win32::Foundation::RECT,
    suggested: windows::Win32::Foundation::RECT,
    work: windows::Win32::Foundation::RECT,
    on_target: bool,
) -> Option<windows::Win32::Foundation::RECT> {
    use windows::Win32::Foundation::RECT;
    let width = actual.right - actual.left;
    let height = actual.bottom - actual.top;
    let max_w = work.right - work.left;
    let max_h = work.bottom - work.top;
    if width <= 0 || height <= 0 || max_w <= 0 || max_h <= 0 {
        return None;
    }
    if on_target && width <= max_w && height <= max_h {
        return None;
    }
    let width = width.min(max_w);
    let height = height.min(max_h);
    let anchor = if on_target { actual } else { suggested };
    let left = anchor.left.clamp(work.left, work.right - width);
    let top = anchor.top.clamp(work.top, work.bottom - height);
    Some(RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    })
}

#[cfg(windows)]
fn monitor_rect_for(
    rect: &windows::Win32::Foundation::RECT,
) -> Option<windows::Win32::Foundation::RECT> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
    };

    // SAFETY: `rect` is a valid `RECT` reference and `info.cbSize` is initialized before calling.
    unsafe {
        let monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some(info.rcMonitor)
    }
}

/// Decides whether `WM_NCCALCSIZE` should restore the full monitor rect after
/// `winit`'s own handler ran via `DefSubclassProc`.
///
/// Workaround for `rust-windowing/winit#4756`: in `winit 0.30.x` on Windows,
/// entering borderless fullscreen from a maximized undecorated window leaves
/// `WINDOWPLACEMENT.showCmd == SW_MAXIMIZE`, so `winit`'s `WM_NCCALCSIZE`
/// clamps `params.rgrc[0]` to the monitor work area (`rcWork`, leaving a
/// taskbar-sized gap) instead of the full monitor (`rcMonitor`). Unmaximized
/// windows with `undecorated_shadow: true` also get a 1px vertical shift.
///
/// Because this runs *after* `DefSubclassProc` and checks `calculated != proposed`,
/// it does not bypass upstream `winit` logic and automatically becomes a no-op
/// once an upgraded `winit` fixes `#4756` (at which point it can be removed).
#[cfg(windows)]
pub(crate) fn should_restore_fullscreen_client_rect(
    presenting: bool,
    window_style: u32,
    proposed: windows::Win32::Foundation::RECT,
    monitor: windows::Win32::Foundation::RECT,
    calculated: windows::Win32::Foundation::RECT,
) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_THICKFRAME};

    let borderless_fullscreen_style = (window_style & (WS_CAPTION.0 | WS_THICKFRAME.0)) == 0;

    presenting && borderless_fullscreen_style && proposed == monitor && calculated != proposed
}
