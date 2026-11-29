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

pub(super) fn window_border_color(palette: Palette) -> u32 {
    let red = (palette.border.r * 255.0).round() as u32;
    let green = (palette.border.g * 255.0).round() as u32;
    let blue = (palette.border.b * 255.0).round() as u32;

    red | (green << 8) | (blue << 16)
}

pub(super) fn shape_window_task(border_color: u32) -> Task<Message> {
    window::oldest()
        .and_then(move |id| window::run(id, move |window| shape_window(window, border_color)))
        .discard()
}

fn shape_window(window: &dyn window::Window, border_color: u32) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DwmSetWindowAttribute,
        };

        let hwnd = HWND(window_handle(window) as *mut c_void);
        let border_thickness = 1_u32;

        install_frame_subclass(hwnd);

        // SAFETY: the handle belongs to the live window passed by Iced.
        unsafe {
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

        let _ = border_color;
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
    let _ = (window, border_color);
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
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{LRESULT, POINT, RECT};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, HTCLIENT, IsZoomed, WM_NCDESTROY, WM_NCHITTEST,
    };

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
        use std::sync::atomic::Ordering;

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
