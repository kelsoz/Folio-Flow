use iced::Task;
use iced::window;

use crate::ui::theme::Palette;

use super::Message;

pub(super) fn window_handle(window: &dyn window::Window) -> isize {
    use window::raw_window_handle::RawWindowHandle;

    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    }
}

fn colorref(color: iced::Color) -> u32 {
    let red = (color.r * 255.0).round() as u32;
    let green = (color.g * 255.0).round() as u32;
    let blue = (color.b * 255.0).round() as u32;

    red | (green << 8) | (blue << 16)
}

pub(super) fn window_border_color(palette: Palette) -> u32 {
    colorref(palette.border)
}

pub(super) fn window_canvas_color(palette: Palette) -> u32 {
    colorref(palette.canvas)
}

pub(super) fn shape_window_task(border_color: u32, canvas_color: u32, dark: bool) -> Task<Message> {
    window::oldest()
        .and_then(move |id| {
            window::run(id, move |window| {
                shape_window(window, border_color, canvas_color, dark)
            })
        })
        .discard()
}

pub(super) fn prepare_window_task(
    border_color: u32,
    canvas_color: u32,
    dark: bool,
) -> Task<Message> {
    window::oldest().and_then(move |id| {
        window::run(id, move |window| {
            shape_window(window, border_color, canvas_color, dark);
            crate::trace::mark("window shown");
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

fn shape_window(window: &dyn window::Window, border_color: u32, canvas_color: u32, dark: bool) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::sync::atomic::Ordering;

        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};

        let hwnd = HWND(window_handle(window) as *mut c_void);
        let border_thickness = 1_u32;
        let dark_mode = u32::from(dark);

        CANVAS_COLOR.store(canvas_color, Ordering::Release);
        install_frame_subclass(hwnd);
        crate::instance::set_window_handle(hwnd.0 as isize);

        // SAFETY: the handle belongs to the live window passed by Iced.
        unsafe {
            if let Some(brush) = canvas_brush_for(canvas_color) {
                let _ = SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
            }
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_mode as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
                (&border_thickness as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        use window::raw_window_handle::{AppKitWindowHandle, RawWindowHandle};

        let _ = (border_color, canvas_color, dark);
        let RawWindowHandle::AppKit(AppKitWindowHandle { ns_view, .. }) = window
            .window_handle()
            .map(|handle| handle.as_raw())
            .unwrap()
        else {
            return;
        };

        // SAFETY: Iced passes the live main-thread NSView.
        unsafe {
            let view = ns_view.as_ptr().cast::<AnyObject>();
            let _: () = msg_send![view, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: 10.0_f64];
                let _: () = msg_send![layer, setMasksToBounds: true];
            }
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (window, border_color, canvas_color, dark);
}

#[cfg(windows)]
const FRAME_SUBCLASS_ID: usize = 1;
#[cfg(windows)]
const RESIZE_EDGE: f32 = 6.0;
#[cfg(windows)]
const RESIZE_CORNER: f32 = 18.0;
#[cfg(windows)]
static FRAME_SUBCLASS_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static FRAME_RESIZE_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);
#[cfg(windows)]
static GRABBING_CURSOR_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static CANVAS_COLOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
static CANVAS_BRUSHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<u32, isize>>,
> = std::sync::LazyLock::new(Default::default);

/// Closed-fist grabbing hand cursor for Windows middle-button panning.
/// Win32's built-in cursor table lacks a grabbing hand (winit maps Grabbing
/// to IDC_SIZEALL), so we rasterise a crisp DPI-aware cursor matching the
/// system cursor metric.
const GRABBING_CURSOR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <path d="M10.0 14.8 V11.4 C10.0 9.9 11.0 9.0 12.0 9.0 C12.8 9.0 13.3 9.4 13.6 9.9 C13.9 8.9 14.7 8.3 15.5 8.3 C16.4 8.3 17.0 8.9 17.2 9.6 C17.6 8.9 18.2 8.6 19.0 8.6 C19.9 8.6 20.5 9.2 20.7 10.2 C21.1 9.8 21.6 9.6 22.1 9.6 C23.2 9.6 24.0 10.5 24.0 11.8 V18.2 C24.0 22.3 21.1 25.0 16.8 25.0 C13.2 25.0 10.6 23.2 8.9 20.4 L6.9 17.1 C6.2 15.9 6.6 14.4 7.7 13.8 C8.6 13.3 9.5 13.8 10.0 14.8 Z"
        fill="#000000" fill-opacity="0.22" transform="translate(0, 1.2)"/>
  <path d="M10.0 14.8 V11.4 C10.0 9.9 11.0 9.0 12.0 9.0 C12.8 9.0 13.3 9.4 13.6 9.9 C13.9 8.9 14.7 8.3 15.5 8.3 C16.4 8.3 17.0 8.9 17.2 9.6 C17.6 8.9 18.2 8.6 19.0 8.6 C19.9 8.6 20.5 9.2 20.7 10.2 C21.1 9.8 21.6 9.6 22.1 9.6 C23.2 9.6 24.0 10.5 24.0 11.8 V18.2 C24.0 22.3 21.1 25.0 16.8 25.0 C13.2 25.0 10.6 23.2 8.9 20.4 L6.9 17.1 C6.2 15.9 6.6 14.4 7.7 13.8 C8.6 13.3 9.5 13.8 10.0 14.8 Z"
        fill="#FFFFFF" stroke="#111111" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"/>
  <path d="M10.0 14.8 V16.8 M13.6 9.9 V14.9 M17.2 9.6 V14.9 M20.7 10.2 V15.1"
        fill="none" stroke="#111111" stroke-width="1.5" stroke-linecap="round"/>
</svg>"##;

#[cfg(windows)]
static GRABBING_CURSORS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<u32, isize>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn set_grabbing_cursor(active: bool) {
    #[cfg(windows)]
    GRABBING_CURSOR_ACTIVE.store(active, std::sync::atomic::Ordering::Release);
    #[cfg(not(windows))]
    let _ = active;
}

pub(super) fn apply_grabbing_cursor_task() -> Task<Message> {
    #[cfg(all(windows, not(test)))]
    {
        window::oldest()
            .and_then(|id| window::run(id, apply_grabbing_cursor))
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
    if let Some(cursor) = grabbing_cursor_for_dpi(dpi) {
        // SAFETY: `cursor` is a valid cached HCURSOR created by `CreateIconIndirect`.
        unsafe {
            SetCursor(Some(cursor));
        }
    }
}

fn rasterize_grabbing_cursor(pixels: u32) -> Option<resvg::tiny_skia::Pixmap> {
    let tree =
        resvg::usvg::Tree::from_data(GRABBING_CURSOR_SVG, &resvg::usvg::Options::default()).ok()?;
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
fn grabbing_cursor_for_dpi(dpi: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HCURSOR> {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject,
    };
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, HCURSOR, ICONINFO, SM_CXCURSOR,
    };

    let dpi = if dpi == 0 { 96 } else { dpi };
    let size = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) }.clamp(24, 128) as u32;

    let mut cache = GRABBING_CURSORS.lock().ok()?;
    if let Some(&raw) = cache.get(&size) {
        return Some(HCURSOR(raw as *mut c_void));
    }

    let pixmap = rasterize_grabbing_cursor(size)?;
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
    for (src_px, dst_px) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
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

    let hotspot = size / 2;
    let icon_info = ICONINFO {
        fIcon: false.into(),
        xHotspot: hotspot,
        yHotspot: hotspot,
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
    cache.insert(size, cursor.0 as isize);
    Some(cursor)
}

#[cfg(windows)]
pub(super) fn set_frame_resize_enabled(enabled: bool) {
    FRAME_RESIZE_ENABLED.store(enabled, std::sync::atomic::Ordering::Release);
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
    if unsafe { SetWindowSubclass(hwnd, Some(frame_subclass), FRAME_SUBCLASS_ID, 0) }.as_bool() {
        FRAME_SUBCLASS_HWND.store(handle, Ordering::Release);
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
        GWL_STYLE, GetClientRect, GetWindowLongW, GetWindowRect, HTCLIENT, IsZoomed,
        NCCALCSIZE_PARAMS, SetCursor, WM_COPYDATA, WM_ERASEBKGND, WM_KILLFOCUS, WM_NCCALCSIZE,
        WM_NCDESTROY, WM_NCHITTEST, WM_SETCURSOR,
    };

    if message == WM_ERASEBKGND {
        let hdc = HDC(wparam.0 as *mut c_void);
        if !hdc.0.is_null()
            && let Some(brush) = canvas_brush_for(CANVAS_COLOR.load(Ordering::Acquire))
        {
            let mut rect = RECT::default();
            // SAFETY: `hwnd` and `hdc` are valid for the duration of `WM_ERASEBKGND`,
            // and `brush` is a cached process-lifetime solid GDI brush.
            unsafe {
                if GetClientRect(hwnd, &mut rect).is_ok() {
                    let _ = FillRect(hdc, &rect, brush);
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
            let presenting = !FRAME_RESIZE_ENABLED.load(Ordering::Acquire);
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

    if message == WM_SETCURSOR
        && GRABBING_CURSOR_ACTIVE.load(Ordering::Acquire)
        && (lparam.0 as u32 & 0xffff) == HTCLIENT
    {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if let Some(cursor) = grabbing_cursor_for_dpi(dpi) {
            // SAFETY: `cursor` is a valid cached HCURSOR created by `CreateIconIndirect`.
            unsafe {
                SetCursor(Some(cursor));
            }
            return LRESULT(1);
        }
    }

    if message == WM_KILLFOCUS {
        GRABBING_CURSOR_ACTIVE.store(false, Ordering::Release);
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
            let presenting = !FRAME_RESIZE_ENABLED.load(Ordering::Acquire);
            let hit = frame_hit_test(rect, point, scale, maximized, presenting);

            if hit != HTCLIENT {
                return LRESULT(hit as isize);
            }
        }
    }

    if message == WM_NCDESTROY {
        GRABBING_CURSOR_ACTIVE.store(false, Ordering::Release);
        crate::instance::unregister_current_window();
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

#[cfg(windows)]
fn restore_and_focus_window(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, SW_RESTORE, SW_SHOW, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    // SAFETY: `hwnd` is the live subclassed window handle.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = BringWindowToTop(hwnd);
    }
}

#[cfg(windows)]
pub(super) fn frame_hit_test(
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
pub(super) fn should_restore_fullscreen_client_rect(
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

#[cfg(test)]
mod tests {
    use super::rasterize_grabbing_cursor;

    #[test]
    fn grabbing_cursor_svg_rasterizes_with_white_fill_and_dark_outline() {
        for size in [32_u32, 56_u32] {
            let pixmap = rasterize_grabbing_cursor(size).expect("cursor pixmap");
            assert_eq!(pixmap.width(), size);
            assert_eq!(pixmap.height(), size);
            let mut white = 0usize;
            let mut dark = 0usize;
            let mut transparent = 0usize;
            for px in pixmap.data().chunks_exact(4) {
                match px {
                    [_, _, _, 0] => transparent += 1,
                    [r, g, b, a] if *a > 240 && *r > 240 && *g > 240 && *b > 240 => white += 1,
                    [r, g, b, a] if *a > 240 && *r < 40 && *g < 40 && *b < 40 => dark += 1,
                    _ => {}
                }
            }
            assert!(white > 30, "size {size}: white={white}");
            assert!(dark > 30, "size {size}: dark={dark}");
            assert!(transparent > 100, "size {size}: transparent={transparent}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn fullscreen_nccalcsize_restores_monitor_rect_only_when_winit_clamps_it() {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            WS_CAPTION, WS_CLIPSIBLINGS, WS_MAXIMIZE, WS_THICKFRAME, WS_VISIBLE,
        };

        use super::should_restore_fullscreen_client_rect;

        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work_area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let shadow_shifted = RECT {
            left: 0,
            top: 1,
            right: 1920,
            bottom: 1081,
        };
        let borderless_maximized_style = (WS_VISIBLE | WS_CLIPSIBLINGS | WS_MAXIMIZE).0;
        let normal_maximized_style =
            (WS_VISIBLE | WS_CLIPSIBLINGS | WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE).0;

        // Maximized -> borderless fullscreen: winit clamps client rect to work_area.
        assert!(should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            monitor,
            monitor,
            work_area,
        ));

        // Windowed -> borderless fullscreen with undecorated_shadow 1px shift.
        assert!(should_restore_fullscreen_client_rect(
            true,
            (WS_VISIBLE | WS_CLIPSIBLINGS).0,
            monitor,
            monitor,
            shadow_shifted,
        ));

        // Upstream winit fixed (#4756): calculated already matches proposed -> no-op.
        assert!(!should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            monitor,
            monitor,
            monitor,
        ));

        // Exiting presentation or regular maximized window: never override winit.
        assert!(!should_restore_fullscreen_client_rect(
            false,
            borderless_maximized_style,
            monitor,
            monitor,
            work_area,
        ));
        assert!(!should_restore_fullscreen_client_rect(
            true,
            normal_maximized_style,
            monitor,
            monitor,
            work_area,
        ));

        // Transient SWP_FRAMECHANGED before SetWindowPos(rcMonitor) proposes outer maximized rect.
        let outer_maximized = RECT {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1040,
        };
        assert!(!should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            outer_maximized,
            monitor,
            work_area,
        ));

        // Secondary monitor with negative coordinates and left-docked taskbar.
        let secondary_monitor = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let secondary_work = RECT {
            left: -1860,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        assert!(should_restore_fullscreen_client_rect(
            true,
            borderless_maximized_style,
            secondary_monitor,
            secondary_monitor,
            secondary_work,
        ));
    }
}
