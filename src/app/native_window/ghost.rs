//! Tear-off card and the drop hit-test that hides it.
//!
//! The hit-test hides the card for one lookup so the cursor lands on the
//! window underneath.

use iced::Task;
use iced::window;

#[cfg(windows)]
use super::window_handle;
use crate::app::Message;

/// Whether the screen cursor is over this window. Iced only reports points
/// inside the window that captured the drag, so a tear-off uses this instead.
pub(crate) fn cursor_over_window_task(id: window::Id) -> Task<bool> {
    window::run(id, cursor_over_window)
}

pub(crate) fn cursor_over_window(window: &dyn window::Window) -> bool {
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
    #[cfg(target_os = "macos")]
    {
        macos_ghost::cursor_over_window(window)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(all(target_os = "macos", not(test)))]
    {
        macos_ghost::tab_drag_ghost_outside()
    }
    #[cfg(not(all(any(windows, target_os = "macos"), not(test))))]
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
    #[cfg(all(target_os = "macos", not(test)))]
    {
        window::run(id, move |window| {
            macos_ghost::place_tab_drag_ghost(window, &title, dark, show)
        })
        .discard()
    }
    #[cfg(not(all(any(windows, target_os = "macos"), not(test))))]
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

#[cfg(target_os = "macos")]
mod macos_ghost {
    use std::sync::atomic::{AtomicIsize, Ordering};

    use iced::window;
    use objc2::msg_send;
    use objc2::runtime::AnyClass;

    use super::super::macos::{CGPoint, ns_window_from};

    static GHOST_WINDOW_NUMBER: AtomicIsize = AtomicIsize::new(0);

    #[cfg(not(test))]
    use super::super::macos::{CGRect, CGSize};
    #[cfg(not(test))]
    use objc2::runtime::{AnyObject, Bool};
    #[cfg(not(test))]
    use std::ffi::{CString, c_void};
    #[cfg(not(test))]
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    #[cfg(not(test))]
    const GHOST_WIDTH: f64 = 236.0;
    #[cfg(not(test))]
    const GHOST_HEADER: f64 = 28.0;
    #[cfg(not(test))]
    const GHOST_HEIGHT: f64 = GHOST_HEADER + 124.0;
    #[cfg(not(test))]
    const NS_WINDOW_STYLE_MASK_BORDERLESS: usize = 0;
    #[cfg(not(test))]
    const NS_BACKING_STORE_BUFFERED: usize = 2;
    /// Above normal and floating windows so the tear-off card stays visible
    /// while dragging over sibling windows.
    #[cfg(not(test))]
    const NS_POPUP_MENU_WINDOW_LEVEL: isize = 101;
    /// `NSWindowCollectionBehaviorMoveToActiveSpace | NSWindowCollectionBehaviorTransient`
    #[cfg(not(test))]
    const NS_COLLECTION_BEHAVIOR: usize = (1 << 1) | (1 << 3);
    /// AppKit `NSTextAlignmentCenter` on macOS (`!TARGET_ABI_USES_IOS_VALUES`).
    #[cfg(not(test))]
    const NS_TEXT_ALIGNMENT_CENTER: isize = 2;
    /// AppKit `NSLineBreakByTruncatingTail`.
    #[cfg(not(test))]
    const NS_LINE_BREAK_BY_TRUNCATING_TAIL: usize = 4;

    #[cfg(not(test))]
    static GHOST_WINDOW: AtomicUsize = AtomicUsize::new(0);
    #[cfg(not(test))]
    static GHOST_PAGE_VIEW: AtomicUsize = AtomicUsize::new(0);
    #[cfg(not(test))]
    static GHOST_TITLE_LABEL: AtomicUsize = AtomicUsize::new(0);
    #[cfg(not(test))]
    static GHOST_OUTSIDE: AtomicBool = AtomicBool::new(false);

    pub(super) fn cursor_over_window(window: &dyn window::Window) -> bool {
        // SAFETY: Called on the AppKit main thread inside `window::run`.
        unsafe {
            let Some(ours) = ns_window_from(window) else {
                return false;
            };
            let Some(ns_event_cls) = AnyClass::get(c"NSEvent") else {
                return false;
            };
            let Some(ns_window_cls) = AnyClass::get(c"NSWindow") else {
                return false;
            };
            let mouse: CGPoint = msg_send![ns_event_cls, mouseLocation];
            let ours_number: isize = msg_send![ours, windowNumber];
            if ours_number <= 0 {
                return false;
            }
            let mut hit: isize = msg_send![
                ns_window_cls,
                windowNumberAtPoint: mouse,
                belowWindowWithWindowNumber: 0isize
            ];
            let ghost_num = GHOST_WINDOW_NUMBER.load(Ordering::Acquire);
            if ghost_num > 0 && hit == ghost_num {
                hit = msg_send![
                    ns_window_cls,
                    windowNumberAtPoint: mouse,
                    belowWindowWithWindowNumber: ghost_num
                ];
            }
            hit == ours_number
        }
    }

    #[cfg(not(test))]
    pub(super) fn tab_drag_ghost_outside() -> bool {
        GHOST_OUTSIDE.load(Ordering::Acquire)
    }

    #[cfg(not(test))]
    pub(super) fn place_tab_drag_ghost(
        window: &dyn window::Window,
        title: &str,
        dark: bool,
        show: bool,
    ) {
        // SAFETY: Called on the AppKit main thread inside `window::run`.
        unsafe {
            let Some(source) = ns_window_from(window) else {
                hide_tab_drag_ghost();
                return;
            };
            if !show {
                hide_tab_drag_ghost();
                return;
            }
            let Some(ns_event_cls) = AnyClass::get(c"NSEvent") else {
                hide_tab_drag_ghost();
                return;
            };
            let mouse: CGPoint = msg_send![ns_event_cls, mouseLocation];
            let frame: CGRect = msg_send![source, frame];
            let content: CGRect = msg_send![source, contentRectForFrameRect: frame];

            // AppKit screen coordinates have origin at bottom-left, Y upward.
            let x = mouse.x - GHOST_WIDTH / 2.0;
            let y = mouse.y + GHOST_HEADER / 2.0 - GHOST_HEIGHT;
            let outside = x < content.origin.x
                || y < content.origin.y
                || x + GHOST_WIDTH > content.origin.x + content.size.width
                || y + GHOST_HEIGHT > content.origin.y + content.size.height;
            GHOST_OUTSIDE.store(outside, Ordering::Release);
            if !outside {
                order_out_ghost();
                return;
            }

            let Some(ghost) = ensure_tab_drag_ghost() else {
                return;
            };
            update_ghost_appearance(ghost, title, dark);
            let target = CGRect {
                origin: CGPoint { x, y },
                size: CGSize {
                    width: GHOST_WIDTH,
                    height: GHOST_HEIGHT,
                },
            };
            let _: () = msg_send![ghost, setFrame: target, display: Bool::YES];
            let _: () = msg_send![ghost, orderFrontRegardless];
            let number: isize = msg_send![ghost, windowNumber];
            GHOST_WINDOW_NUMBER.store(number, Ordering::Release);
        }
    }

    #[cfg(not(test))]
    unsafe fn hide_tab_drag_ghost() {
        GHOST_OUTSIDE.store(false, Ordering::Release);
        unsafe { order_out_ghost() };
    }

    #[cfg(not(test))]
    unsafe fn order_out_ghost() {
        let ptr = GHOST_WINDOW.load(Ordering::Acquire) as *mut AnyObject;
        if !ptr.is_null() {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = unsafe { msg_send![ptr, orderOut: nil] };
        }
    }

    #[cfg(not(test))]
    unsafe fn ensure_tab_drag_ghost() -> Option<*mut AnyObject> {
        let existing = GHOST_WINDOW.load(Ordering::Acquire) as *mut AnyObject;
        if !existing.is_null() {
            return Some(existing);
        }
        let ns_window_cls = AnyClass::get(c"NSWindow")?;
        let ns_view_cls = AnyClass::get(c"NSView")?;
        let ns_text_field_cls = AnyClass::get(c"NSTextField")?;
        let ns_color_cls = AnyClass::get(c"NSColor")?;
        let ns_font_cls = AnyClass::get(c"NSFont")?;

        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: GHOST_WIDTH,
                height: GHOST_HEIGHT,
            },
        };
        unsafe {
            let alloc: *mut AnyObject = msg_send![ns_window_cls, alloc];
            let ghost: *mut AnyObject = msg_send![
                alloc,
                initWithContentRect: rect,
                styleMask: NS_WINDOW_STYLE_MASK_BORDERLESS,
                backing: NS_BACKING_STORE_BUFFERED,
                defer: Bool::NO
            ];
            if ghost.is_null() {
                return None;
            }
            let clear: *mut AnyObject = msg_send![ns_color_cls, clearColor];
            let _: () = msg_send![ghost, setOpaque: Bool::NO];
            let _: () = msg_send![ghost, setBackgroundColor: clear];
            let _: () = msg_send![ghost, setHasShadow: Bool::YES];
            let _: () = msg_send![ghost, setIgnoresMouseEvents: Bool::YES];
            let _: () = msg_send![ghost, setLevel: NS_POPUP_MENU_WINDOW_LEVEL];
            let _: () = msg_send![ghost, setReleasedWhenClosed: Bool::NO];
            let _: () = msg_send![ghost, setCollectionBehavior: NS_COLLECTION_BEHAVIOR];

            let content: *mut AnyObject = msg_send![ghost, contentView];
            if content.is_null() {
                return None;
            }
            let _: () = msg_send![content, setWantsLayer: Bool::YES];
            let content_layer: *mut AnyObject = msg_send![content, layer];
            if !content_layer.is_null() {
                let _: () = msg_send![content_layer, setCornerRadius: 12.0f64];
                let _: () = msg_send![content_layer, setMasksToBounds: Bool::YES];
                let _: () = msg_send![content_layer, setBorderWidth: 1.0f64];
            }

            // Inner page schematic centered below the header.
            let inset = 6.0;
            let page_w = (GHOST_WIDTH * 0.42).round();
            let page_h = GHOST_HEIGHT - GHOST_HEADER - inset * 2.0;
            let page_rect = CGRect {
                origin: CGPoint {
                    x: ((GHOST_WIDTH - page_w) / 2.0).round(),
                    y: inset,
                },
                size: CGSize {
                    width: page_w,
                    height: page_h,
                },
            };
            let page_alloc: *mut AnyObject = msg_send![ns_view_cls, alloc];
            let page_view: *mut AnyObject = msg_send![page_alloc, initWithFrame: page_rect];
            if !page_view.is_null() {
                let _: () = msg_send![page_view, setWantsLayer: Bool::YES];
                let page_layer: *mut AnyObject = msg_send![page_view, layer];
                if !page_layer.is_null() {
                    let _: () = msg_send![page_layer, setCornerRadius: 4.0f64];
                }
                let _: () = msg_send![content, addSubview: page_view];
                GHOST_PAGE_VIEW.store(page_view as usize, Ordering::Release);
            }

            // Title label in the top header strip.
            let label_rect = CGRect {
                origin: CGPoint {
                    x: 12.0,
                    y: GHOST_HEIGHT - GHOST_HEADER + 5.0,
                },
                size: CGSize {
                    width: GHOST_WIDTH - 24.0,
                    height: 18.0,
                },
            };
            let label_alloc: *mut AnyObject = msg_send![ns_text_field_cls, alloc];
            let label: *mut AnyObject = msg_send![label_alloc, initWithFrame: label_rect];
            if !label.is_null() {
                let _: () = msg_send![label, setBezeled: Bool::NO];
                let _: () = msg_send![label, setDrawsBackground: Bool::NO];
                let _: () = msg_send![label, setEditable: Bool::NO];
                let _: () = msg_send![label, setSelectable: Bool::NO];
                let _: () = msg_send![label, setAlignment: NS_TEXT_ALIGNMENT_CENTER];
                let _: () = msg_send![label, setLineBreakMode: NS_LINE_BREAK_BY_TRUNCATING_TAIL];
                let _: () = msg_send![label, setMaximumNumberOfLines: 1isize];
                let font: *mut AnyObject = msg_send![ns_font_cls, systemFontOfSize: 12.0f64];
                if !font.is_null() {
                    let _: () = msg_send![label, setFont: font];
                }
                let _: () = msg_send![content, addSubview: label];
                GHOST_TITLE_LABEL.store(label as usize, Ordering::Release);
            }

            GHOST_WINDOW.store(ghost as usize, Ordering::Release);
            Some(ghost)
        }
    }

    #[cfg(not(test))]
    unsafe fn update_ghost_appearance(ghost: *mut AnyObject, title: &str, dark: bool) {
        let Some(ns_color_cls) = AnyClass::get(c"NSColor") else {
            return;
        };
        let Some(ns_string_cls) = AnyClass::get(c"NSString") else {
            return;
        };
        let (card_rgba, border_rgba, page_rgba, text_rgba) = if dark {
            (
                (0.173f64, 0.157f64, 0.157f64, 0.94f64),
                (1.0f64, 1.0f64, 1.0f64, 0.14f64),
                (0.290f64, 0.275f64, 0.275f64, 1.0f64),
                (0.949f64, 0.941f64, 0.941f64, 1.0f64),
            )
        } else {
            (
                (0.980f64, 0.973f64, 0.973f64, 0.96f64),
                (0.0f64, 0.0f64, 0.0f64, 0.10f64),
                (1.0f64, 1.0f64, 1.0f64, 1.0f64),
                (0.118f64, 0.110f64, 0.110f64, 1.0f64),
            )
        };
        unsafe {
            let content: *mut AnyObject = msg_send![ghost, contentView];
            if !content.is_null() {
                let layer: *mut AnyObject = msg_send![content, layer];
                if !layer.is_null() {
                    let card_color: *mut AnyObject = msg_send![
                        ns_color_cls,
                        colorWithSRGBRed: card_rgba.0,
                        green: card_rgba.1,
                        blue: card_rgba.2,
                        alpha: card_rgba.3
                    ];
                    let card_cg: *const c_void = msg_send![card_color, CGColor];
                    let _: () = msg_send![layer, setBackgroundColor: card_cg];

                    let border_color: *mut AnyObject = msg_send![
                        ns_color_cls,
                        colorWithSRGBRed: border_rgba.0,
                        green: border_rgba.1,
                        blue: border_rgba.2,
                        alpha: border_rgba.3
                    ];
                    let border_cg: *const c_void = msg_send![border_color, CGColor];
                    let _: () = msg_send![layer, setBorderColor: border_cg];
                }
            }
            let page_view = GHOST_PAGE_VIEW.load(Ordering::Acquire) as *mut AnyObject;
            if !page_view.is_null() {
                let layer: *mut AnyObject = msg_send![page_view, layer];
                if !layer.is_null() {
                    let page_color: *mut AnyObject = msg_send![
                        ns_color_cls,
                        colorWithSRGBRed: page_rgba.0,
                        green: page_rgba.1,
                        blue: page_rgba.2,
                        alpha: page_rgba.3
                    ];
                    let page_cg: *const c_void = msg_send![page_color, CGColor];
                    let _: () = msg_send![layer, setBackgroundColor: page_cg];
                }
            }
            let label = GHOST_TITLE_LABEL.load(Ordering::Acquire) as *mut AnyObject;
            if !label.is_null() {
                let text_color: *mut AnyObject = msg_send![
                    ns_color_cls,
                    colorWithSRGBRed: text_rgba.0,
                    green: text_rgba.1,
                    blue: text_rgba.2,
                    alpha: text_rgba.3
                ];
                let _: () = msg_send![label, setTextColor: text_color];
                if let Ok(c_title) = CString::new(title) {
                    let ns_str: *mut AnyObject =
                        msg_send![ns_string_cls, stringWithUTF8String: c_title.as_ptr()];
                    if !ns_str.is_null() {
                        let _: () = msg_send![label, setStringValue: ns_str];
                    }
                }
            }
        }
    }
}
