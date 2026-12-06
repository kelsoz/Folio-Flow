//! Tear-off card and the drop hit-test that hides it.
//!
//! The hit-test hides the card for one lookup so the cursor lands on the
//! window underneath.

use iced::Task;
use iced::window;

use super::window_handle;
use crate::app::Message;

/// Whether the screen cursor is over this window. Iced only reports points
/// inside the window that captured the drag, so a tear-off uses this instead.
pub(crate) fn cursor_over_window_task(id: window::Id) -> Task<bool> {
    window::run(id, cursor_over_window)
}

fn cursor_over_window(window: &dyn window::Window) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::UI::WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint,
        };
        let handle = window_handle(window);
        if handle == 0 {
            return false;
        }
        let ours = HWND(handle as *mut _);
        let mut point = POINT::default();
        // SAFETY: `ours` is the live iced window, and `point` is a stack POINT.
        unsafe {
            if GetCursorPos(&mut point).is_err() {
                return false;
            }
            let under = WindowFromPoint(point);
            if under.0.is_null() {
                return false;
            }
            // The tear-off card sits above the destination. Hide it for the
            // hit test so the drop lands on the window underneath.
            #[cfg(not(test))]
            let under = if under == ghost_hwnd() {
                use windows::Win32::UI::WindowsAndMessaging::{
                    SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow,
                };
                let ghost = under;
                let _ = ShowWindow(ghost, SW_HIDE);
                let under = WindowFromPoint(point);
                let _ = ShowWindow(ghost, SW_SHOWNOACTIVATE);
                if under.0.is_null() {
                    return false;
                }
                under
            } else {
                under
            };
            let root = GetAncestor(under, GA_ROOT);
            let top = if root.0.is_null() { under } else { root };
            top == ours
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        false
    }
}

/// True while the tear-off schematic is drawn outside the source window.
pub(crate) fn tab_drag_ghost_outside() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        GHOST_OUTSIDE.load(std::sync::atomic::Ordering::Acquire)
    }
    #[cfg(not(all(windows, not(test))))]
    {
        false
    }
}

/// Moves a click-through copy of the tear-off card to the system cursor when
/// the pointer is outside `id`. The card is not a document window.
pub(crate) fn sync_tab_drag_ghost_task(
    id: window::Id,
    title: String,
    dark: bool,
    show: bool,
) -> Task<Message> {
    #[cfg(all(windows, not(test)))]
    {
        window::run(id, move |window| {
            place_tab_drag_ghost(window, &title, dark, show)
        })
        .discard()
    }
    #[cfg(not(all(windows, not(test))))]
    {
        let _ = (id, title, dark, show);
        Task::none()
    }
}

#[cfg(all(windows, not(test)))]
static GHOST_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(all(windows, not(test)))]
static GHOST_OUTSIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(all(windows, not(test)))]
static GHOST_DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(all(windows, not(test)))]
static GHOST_TITLE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
#[cfg(all(windows, not(test)))]
static GHOST_CLASS: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

#[cfg(all(windows, not(test)))]
fn place_tab_drag_ghost(window: &dyn window::Window, title: &str, dark: bool, show: bool) {
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SetWindowPos, ShowWindow,
    };

    let source = HWND(window_handle(window) as *mut _);
    if !show || source.0.is_null() {
        hide_tab_drag_ghost();
        return;
    }
    let mut point = POINT::default();
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: `source` is the live iced window. The card uses the client area,
    // so it can sit half inside that window and half outside it.
    let ready = unsafe {
        GetCursorPos(&mut point).is_ok()
            && windows::Win32::UI::WindowsAndMessaging::GetClientRect(source, &mut client).is_ok()
            && windows::Win32::Graphics::Gdi::ClientToScreen(source, &mut origin).as_bool()
    };
    if !ready {
        hide_tab_drag_ghost();
        return;
    }
    let dpi = unsafe { GetDpiForWindow(source) }.max(96) as f32;
    let scale = dpi / 96.0;
    let width = (236.0 * scale).round() as i32;
    let header = (28.0 * scale).round() as i32;
    let height = header + (124.0 * scale).round() as i32;
    let x = point.x - width / 2;
    let y = point.y - header / 2;
    let outside = x < origin.x
        || y < origin.y
        || x + width > origin.x + client.right
        || y + height > origin.y + client.bottom;
    GHOST_OUTSIDE.store(outside, Ordering::Release);
    if !outside {
        let hwnd = ghost_hwnd();
        if !hwnd.0.is_null() {
            // SAFETY: the handle is the popup created below, still owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        return;
    }
    if let Ok(mut stored) = GHOST_TITLE.lock() {
        stored.clone_from(&title.to_owned());
    }
    GHOST_DARK.store(dark, Ordering::Release);
    let hwnd = ensure_tab_drag_ghost(source);
    if hwnd.0.is_null() {
        return;
    }
    // SAFETY: `hwnd` is the live popup. It stays topmost and does not activate.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

#[cfg(all(windows, not(test)))]
fn ghost_hwnd() -> windows::Win32::Foundation::HWND {
    use std::sync::atomic::Ordering;
    windows::Win32::Foundation::HWND(GHOST_HWND.load(Ordering::Acquire) as *mut _)
}

#[cfg(all(windows, not(test)))]
fn hide_tab_drag_ghost() {
    use std::sync::atomic::Ordering;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    GHOST_OUTSIDE.store(false, Ordering::Release);
    let hwnd = ghost_hwnd();
    GHOST_HWND.store(0, Ordering::Release);
    if !hwnd.0.is_null() {
        // SAFETY: the handle belongs to the popup created on this thread.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

#[cfg(all(windows, not(test)))]
fn ensure_tab_drag_ghost(
    owner: windows::Win32::Foundation::HWND,
) -> windows::Win32::Foundation::HWND {
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND};
    use windows::Win32::Graphics::Gdi::HBRUSH;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, GWLP_HINSTANCE, GetWindowLongPtrW, LWA_COLORKEY, RegisterClassExW,
        SetLayeredWindowAttributes, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    let existing = ghost_hwnd();
    if !existing.0.is_null() {
        return existing;
    }
    // SAFETY: `owner` is the live source window. Its module owns the class.
    let instance = HINSTANCE(unsafe { GetWindowLongPtrW(owner, GWLP_HINSTANCE) } as *mut _);
    if GHOST_CLASS.load(Ordering::Acquire) == 0 {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tab_drag_ghost_wndproc),
            hInstance: instance,
            lpszClassName: windows::core::w!("FolioFlowTabDragGhost"),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            ..Default::default()
        };
        // SAFETY: the class name and procedure are process-lifetime statics.
        let atom = unsafe { RegisterClassExW(&class) };
        if atom == 0 {
            return HWND::default();
        }
        GHOST_CLASS.store(atom, Ordering::Release);
    }
    // SAFETY: the class was registered above. The popup never activates and
    // passes hit-testing through so a drop still lands on the window under it.
    let created = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            windows::core::w!("FolioFlowTabDragGhost"),
            windows::core::w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    };
    let Ok(hwnd) = created else {
        return HWND::default();
    };
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0x00FF_00FF), 0, LWA_COLORKEY);
    }
    GHOST_HWND.store(hwnd.0 as isize, Ordering::Release);
    hwnd
}

#[cfg(all(windows, not(test)))]
unsafe extern "system" fn tab_drag_ghost_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use std::sync::atomic::Ordering;

    use windows::Win32::Foundation::{COLORREF, LRESULT, RECT};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DEFAULT_GUI_FONT, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX,
        DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject,
        NULL_PEN, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, HTTRANSPARENT, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT,
    };

    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if message == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if message != WM_PAINT {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let mut paint = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
    if hdc.is_invalid() {
        return LRESULT(0);
    }
    let mut bounds = RECT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut bounds);
    }
    let width = (bounds.right - bounds.left).max(1);
    let height = (bounds.bottom - bounds.top).max(1);
    let dark = GHOST_DARK.load(Ordering::Acquire);
    let title = GHOST_TITLE
        .lock()
        .map(|title| title.clone())
        .unwrap_or_default();
    let card = if dark { 0x002C_2828 } else { 0x00FA_F8F8 };
    let page = if dark { 0x004A_4646 } else { 0x00FF_FFFF };
    let text = if dark { 0x00F2_F0F0 } else { 0x001E_1C1C };
    unsafe {
        let chroma = CreateSolidBrush(COLORREF(0x00FF_00FF));
        if !chroma.is_invalid() {
            FillRect(hdc, &bounds, chroma);
            let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(chroma.0));
        }
        let pen = GetStockObject(NULL_PEN);
        let old_pen = SelectObject(hdc, pen);
        fill_round(
            hdc,
            0,
            0,
            width,
            height,
            (12.0 * width as f32 / 236.0).round() as i32,
            card,
        );
        let header = (28.0 * height as f32 / 152.0).round() as i32;
        let inset = (6.0 * width as f32 / 236.0).round() as i32;
        let page_w = (width as f32 * 0.42).round() as i32;
        let page_left = (width - page_w) / 2;
        fill_round(
            hdc,
            page_left,
            header + inset,
            page_left + page_w,
            height - inset,
            (4.0 * width as f32 / 236.0).round().max(1.0) as i32,
            page,
        );
        let font = GetStockObject(DEFAULT_GUI_FONT);
        if !font.is_invalid() {
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, COLORREF(text));
            let mut header_rect = RECT {
                left: 14,
                top: 0,
                right: width - 8,
                bottom: header.max(1),
            };
            let mut wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = DrawTextW(
                hdc,
                &mut wide,
                &mut header_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(hdc, old_font);
        }
        SelectObject(hdc, old_pen);
        let _ = EndPaint(hwnd, &paint);
    }
    LRESULT(0)
}

#[cfg(all(windows, not(test)))]
unsafe fn fill_round(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
    color: u32,
) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, RoundRect, SelectObject};

    if right <= left || bottom <= top {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        if brush.is_invalid() {
            return;
        }
        let old = SelectObject(hdc, windows::Win32::Graphics::Gdi::HGDIOBJ(brush.0));
        let _ = RoundRect(hdc, left, top, right, bottom, radius * 2, radius * 2);
        SelectObject(hdc, old);
        let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(brush.0));
    }
}
