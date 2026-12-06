use iced::Task;
use iced::window;

use crate::ui::theme::Palette;

use super::Message;

/// Native trackpad gesture events forwarded from AppKit on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackpadGesture {
    /// Two-finger pinch-to-zoom (`NSEvent.magnification`) anchored at `position`
    /// in window logical coordinates (top-left origin).
    Magnify {
        magnification: f32,
        position: iced::Point,
    },
    /// Two-finger double-tap smart zoom (`smartMagnifyWithEvent:`) anchored at
    /// `position` in window logical coordinates (top-left origin).
    SmartMagnify { position: iced::Point },
    /// Two-finger trackpad rotation (`rotateWithEvent:`, degrees counterclockwise)
    /// anchored at `position` in window logical coordinates (top-left origin).
    Rotate {
        degrees: f32,
        position: iced::Point,
        ended: bool,
    },
    /// Two-finger trackpad scroll gesture or OS momentum glide ended (`NSEventPhaseEnded`/`Cancelled`),
    /// signalling any elastic overscroll to snap back immediately.
    ScrollEnded { momentum: bool },
}

/// Returns whether the latest macOS precision scroll wheel event is a direct
/// finger-on-trackpad drag or an OS inertial momentum glide.
#[cfg(target_os = "macos")]
pub(crate) fn current_scroll_phase() -> crate::motion::TrackpadScrollPhase {
    macos::current_scroll_phase()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn current_scroll_phase() -> crate::motion::TrackpadScrollPhase {
    crate::motion::TrackpadScrollPhase::Direct
}

#[cfg(target_os = "macos")]
pub(super) fn install_trackpad_sink(sink: Box<dyn Fn(TrackpadGesture) + Send + Sync>) {
    macos::install_trackpad_sink(sink);
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub(super) fn install_trackpad_sink(_sink: Box<dyn Fn(TrackpadGesture) + Send + Sync>) {}

/// Whether the screen cursor is over this window. Iced only reports points
/// inside the window that captured the drag, so a tear-off uses this instead.
pub(super) fn cursor_over_window_task(id: window::Id) -> Task<bool> {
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

/// `DWMWA_COLOR_DEFAULT`: let DWM paint the frame. With "accent color on title
/// bars and window borders" enabled, DWM itself uses the accent only while the
/// window is active. macOS has no such setting.
#[cfg(any(windows, test))]
const SYSTEM_BORDER: u32 = 0xFFFF_FFFF;

/// Windows-only border choice. When the system accent-on-borders setting is on,
/// return [`SYSTEM_BORDER`] so the window frame keeps the built-in active and
/// inactive colors. Otherwise keep Folio Flow's own border.
#[cfg(any(windows, test))]
fn border_color_with_accent(app_border: u32, prevalence: Option<u32>) -> u32 {
    if prevalence == Some(1) {
        SYSTEM_BORDER
    } else {
        app_border
    }
}

pub(super) fn window_canvas_color(palette: Palette) -> u32 {
    colorref(palette.canvas)
}

pub(super) fn shape_window_task(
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

pub(super) fn prepare_window_task(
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
        use std::ffi::c_void;
        use std::sync::atomic::Ordering;

        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
            DwmSetWindowAttribute,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};

        let hwnd = HWND(window_handle(window) as *mut c_void);
        let border_thickness = 1_u32;
        let dark_mode = u32::from(dark);

        CANVAS_COLOR.store(canvas_color, Ordering::Release);
        APP_BORDER_COLOR.store(border_color, Ordering::Release);
        install_frame_subclass(hwnd);
        if _process_entry {
            crate::instance::set_window_handle(hwnd.0 as isize);
        }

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
            apply_frame_border(hwnd);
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
        // No accent-on-border setting on macOS. Leave the system title bar alone.
        macos::configure_window(window, dark);
        let _ = (border_color, canvas_color);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (window, border_color, canvas_color, dark);
}

#[cfg(windows)]
fn apply_frame_border(hwnd: windows::Win32::Foundation::HWND) {
    use std::sync::atomic::Ordering;

    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};

    let color = effective_window_border(APP_BORDER_COLOR.load(Ordering::Acquire));
    // SAFETY: `hwnd` is the live window, and `color` is a COLORREF dword.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&color as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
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
pub(super) fn set_window_movable_task(target: window::Id, movable: bool) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(move |id| window::run(id, move |w| macos::set_movable(w, movable)))
        .discard()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn set_window_movable_task(_target: window::Id, _movable: bool) -> Task<Message> {
    Task::none()
}

#[cfg(target_os = "macos")]
pub(super) fn toggle_maximize_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target).then(|id| window::run(id, macos::toggle_zoom_programmatic).discard())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn toggle_maximize_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(window::toggle_maximize::<Message>)
        .discard()
}

#[cfg(target_os = "macos")]
pub(super) fn activate_foreground_task(target: window::Id) -> Task<Message> {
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
pub(super) fn activate_foreground_task(target: window::Id) -> Task<Message> {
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
pub(super) fn enter_macos_presentation_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(|id| window::run(id, macos::enter_presentation))
        .discard()
}

#[cfg(target_os = "macos")]
pub(super) fn exit_macos_presentation_task(target: window::Id) -> Task<Message> {
    if cfg!(test) {
        return Task::none();
    }
    Task::done(target)
        .then(|id| window::run(id, macos::exit_presentation))
        .discard()
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_char;
    use std::sync::{Mutex, OnceLock};

    use iced::window;
    use iced::window::raw_window_handle::RawWindowHandle;
    use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel};
    use objc2::{Encode, Encoding, msg_send, sel};

    const NS_WINDOW_STYLE_MASK_BORDERLESS: usize = 0;
    const NS_WINDOW_STYLE_MASK_FULL_SCREEN: usize = 1 << 14;
    const NS_WINDOW_TITLE_HIDDEN: isize = 1;
    const NS_WINDOW_TOOLBAR_STYLE_UNIFIED: isize = 3;
    const NS_WINDOW_TABBING_MODE_DISALLOWED: isize = 2;
    /// One level above `NSMainMenuWindowLevel` (24) so borderless presentation
    /// cleanly covers both the menu bar and Dock on the current desktop Space.
    const NS_PRESENTATION_WINDOW_LEVEL: isize = 25;
    const NS_APP_PRESENTATION_HIDE_DOCK: usize = 1 << 1;
    const NS_APP_PRESENTATION_HIDE_MENU_BAR: usize = 1 << 3;

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub(super) struct CGPoint {
        pub(super) x: f64,
        pub(super) y: f64,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub(super) struct CGSize {
        pub(super) width: f64,
        pub(super) height: f64,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub(super) struct CGRect {
        pub(super) origin: CGPoint,
        pub(super) size: CGSize,
    }

    // SAFETY: `CGPoint`, `CGSize`, and `CGRect` match CoreGraphics 64-bit macOS
    // ABI layouts (`double` fields) so `objc2::msg_send!` handles `objc_msgSend_stret`
    // on `x86_64` and `objc_msgSend` on `arm64` accurately.
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    unsafe impl Encode for CGRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    #[derive(Debug, Clone, Copy)]
    struct PresentationRestore {
        ns_window: usize,
        was_native_fullscreen: bool,
        frame: CGRect,
        style_mask: usize,
        level: isize,
        has_shadow: bool,
        presentation_options: usize,
    }

    struct ObserverPtr(*mut AnyObject);
    // SAFETY: accessed only on the AppKit main thread.
    unsafe impl Send for ObserverPtr {}
    unsafe impl Sync for ObserverPtr {}

    static WINDOW_OBSERVER: OnceLock<ObserverPtr> = OnceLock::new();
    static OBSERVED_WINDOWS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static APP_OBSERVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static CONSTRAIN_HOOKED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static ORIG_CONSTRAIN_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static ZOOM_HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static ORIG_ZOOM_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static ORIG_PERFORM_ZOOM_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static ORIG_ZOOM_FILL_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static ALLOW_PROGRAMMATIC_ZOOM: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static PRESENTATION_STATE: Mutex<Option<PresentationRestore>> = Mutex::new(None);
    type TrackpadSink = Box<dyn Fn(super::TrackpadGesture) + Send + Sync>;
    static TRACKPAD_SINK: Mutex<Option<TrackpadSink>> = Mutex::new(None);
    static TRACKPAD_HOOKED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static ORIG_MAGNIFY_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static ORIG_SMART_MAGNIFY_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static ORIG_ROTATE_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static ORIG_SCROLL_WHEEL_IMP: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    /// 0 = Direct finger drag, 1 = OS inertial momentum glide.
    static SCROLL_PHASE_KIND: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

    const NS_EVENT_PHASE_BEGAN: usize = 1 << 0;
    const NS_EVENT_PHASE_CHANGED: usize = 1 << 2;
    const NS_EVENT_PHASE_ENDED: usize = 1 << 3;
    const NS_EVENT_PHASE_CANCELLED: usize = 1 << 4;

    pub(super) fn current_scroll_phase() -> crate::motion::TrackpadScrollPhase {
        if SCROLL_PHASE_KIND.load(std::sync::atomic::Ordering::Acquire) == 1 {
            crate::motion::TrackpadScrollPhase::Momentum
        } else {
            crate::motion::TrackpadScrollPhase::Direct
        }
    }

    pub(super) fn install_trackpad_sink(sink: TrackpadSink) {
        if let Ok(mut guard) = TRACKPAD_SINK.lock() {
            *guard = Some(sink);
        }
    }

    fn emit_trackpad_gesture(gesture: super::TrackpadGesture) {
        if let Ok(guard) = TRACKPAD_SINK.lock()
            && let Some(sink) = guard.as_ref()
        {
            sink(gesture);
        }
    }

    unsafe fn event_logical_position(
        ns_view: *mut AnyObject,
        event: *mut AnyObject,
    ) -> Option<iced::Point> {
        if ns_view.is_null() || event.is_null() {
            return None;
        }
        unsafe {
            let window_pt: CGPoint = msg_send![event, locationInWindow];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let view_pt: CGPoint = msg_send![ns_view, convertPoint: window_pt, fromView: nil];
            let bounds: CGRect = msg_send![ns_view, bounds];
            let is_flipped: Bool = msg_send![ns_view, isFlipped];
            Some(view_point_to_logical(view_pt, bounds, is_flipped.as_bool()))
        }
    }

    extern "C" fn trackpad_magnify_with_event(
        this: *mut AnyObject,
        cmd: Sel,
        event: *mut AnyObject,
    ) {
        if !event.is_null()
            && let Some(position) = unsafe { event_logical_position(this, event) }
        {
            let magnification: f64 = unsafe { msg_send![event, magnification] };
            if magnification.is_finite() && magnification != 0.0 {
                emit_trackpad_gesture(super::TrackpadGesture::Magnify {
                    magnification: magnification as f32,
                    position,
                });
            }
        }
        let orig = ORIG_MAGNIFY_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 && orig != trackpad_magnify_with_event as *const () as usize {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, event);
        }
    }

    extern "C" fn trackpad_smart_magnify_with_event(
        this: *mut AnyObject,
        cmd: Sel,
        event: *mut AnyObject,
    ) {
        if !event.is_null()
            && let Some(position) = unsafe { event_logical_position(this, event) }
        {
            emit_trackpad_gesture(super::TrackpadGesture::SmartMagnify { position });
        }
        let orig = ORIG_SMART_MAGNIFY_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 && orig != trackpad_smart_magnify_with_event as *const () as usize {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, event);
        }
    }

    extern "C" fn trackpad_rotate_with_event(
        this: *mut AnyObject,
        cmd: Sel,
        event: *mut AnyObject,
    ) {
        if !event.is_null()
            && let Some(position) = unsafe { event_logical_position(this, event) }
        {
            let degrees: f32 = unsafe { msg_send![event, rotation] };
            let phase: usize = unsafe { msg_send![event, phase] };
            let ended = (phase & (NS_EVENT_PHASE_ENDED | NS_EVENT_PHASE_CANCELLED)) != 0;
            if ended || (degrees.is_finite() && degrees != 0.0) {
                emit_trackpad_gesture(super::TrackpadGesture::Rotate {
                    degrees: if degrees.is_finite() { degrees } else { 0.0 },
                    position,
                    ended,
                });
            }
        }
        let orig = ORIG_ROTATE_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 && orig != trackpad_rotate_with_event as *const () as usize {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, event);
        }
    }

    extern "C" fn trackpad_scroll_wheel(this: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
        if !event.is_null() {
            unsafe {
                let has_precise: Bool = msg_send![event, hasPreciseScrollingDeltas];
                if has_precise.as_bool() {
                    let phase: usize = msg_send![event, phase];
                    let momentum_phase: usize = msg_send![event, momentumPhase];
                    let is_momentum =
                        (momentum_phase & (NS_EVENT_PHASE_BEGAN | NS_EVENT_PHASE_CHANGED)) != 0;
                    SCROLL_PHASE_KIND
                        .store(u8::from(is_momentum), std::sync::atomic::Ordering::Release);
                    let direct_ended =
                        (phase & (NS_EVENT_PHASE_ENDED | NS_EVENT_PHASE_CANCELLED)) != 0;
                    let momentum_ended =
                        (momentum_phase & (NS_EVENT_PHASE_ENDED | NS_EVENT_PHASE_CANCELLED)) != 0;
                    if direct_ended {
                        emit_trackpad_gesture(super::TrackpadGesture::ScrollEnded {
                            momentum: false,
                        });
                    } else if momentum_ended {
                        SCROLL_PHASE_KIND.store(0, std::sync::atomic::Ordering::Release);
                        emit_trackpad_gesture(super::TrackpadGesture::ScrollEnded {
                            momentum: true,
                        });
                    }
                } else {
                    SCROLL_PHASE_KIND.store(0, std::sync::atomic::Ordering::Release);
                }
            }
        }
        let orig = ORIG_SCROLL_WHEEL_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 && orig != trackpad_scroll_wheel as *const () as usize {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, event);
        }
    }

    /// Hooks `magnifyWithEvent:`, `smartMagnifyWithEvent:`, and `scrollWheel:`
    /// on `WinitView` so macOS trackpad pinch-to-zoom, smart-zoom, and native
    /// scroll phases (`phase` / `momentumPhase`) reach Folio Flow.
    unsafe fn ensure_trackpad_hooks(ns_view: *mut AnyObject) {
        if ns_view.is_null() || TRACKPAD_HOOKED.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        unsafe {
            let cls = objc2::ffi::object_getClass(ns_view) as *mut AnyClass;
            if cls.is_null() {
                return;
            }
            let super_cls = objc2::ffi::class_getSuperclass(cls);
            let hooks: [(
                Sel,
                &std::sync::atomic::AtomicUsize,
                extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            ); 4] = [
                (
                    sel!(magnifyWithEvent:),
                    &ORIG_MAGNIFY_IMP,
                    trackpad_magnify_with_event,
                ),
                (
                    sel!(smartMagnifyWithEvent:),
                    &ORIG_SMART_MAGNIFY_IMP,
                    trackpad_smart_magnify_with_event,
                ),
                (
                    sel!(rotateWithEvent:),
                    &ORIG_ROTATE_IMP,
                    trackpad_rotate_with_event,
                ),
                (
                    sel!(scrollWheel:),
                    &ORIG_SCROLL_WHEEL_IMP,
                    trackpad_scroll_wheel,
                ),
            ];
            for (selector, orig_slot, handler) in hooks {
                let super_imp = if !super_cls.is_null() {
                    (*super_cls)
                        .instance_method(selector)
                        .map(|method| method.implementation() as usize)
                        .unwrap_or(0)
                } else {
                    0
                };
                let new_imp: Imp = std::mem::transmute::<
                    extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
                    Imp,
                >(handler);
                let prev =
                    objc2::ffi::class_replaceMethod(cls, selector, new_imp, c"v@:@".as_ptr());
                let orig = prev.map(|imp| imp as usize).unwrap_or(super_imp);
                orig_slot.store(orig, std::sync::atomic::Ordering::Release);
            }
        }
    }

    fn is_presenting_borderless() -> bool {
        PRESENTATION_STATE
            .lock()
            .ok()
            .and_then(|guard| *guard)
            .is_some_and(|state| !state.was_native_fullscreen)
    }

    extern "C" fn constrain_frame_rect(
        this: *mut AnyObject,
        cmd: Sel,
        frame_rect: CGRect,
        screen: *mut AnyObject,
    ) -> CGRect {
        // Bypass AppKit's default menu-bar clamping while in Keynote-style
        // borderless presentation so the window truly fills (0, 0, W, H).
        if is_presenting_borderless() {
            return frame_rect;
        }
        let orig = ORIG_CONSTRAIN_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 {
            let f: extern "C" fn(*mut AnyObject, Sel, CGRect, *mut AnyObject) -> CGRect =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, frame_rect, screen)
        } else {
            frame_rect
        }
    }

    /// Hooks `-[WinitWindow constrainFrameRect:toScreen:]` once so borderless
    /// presentation is never clamped below the menu bar by AppKit.
    unsafe fn ensure_constrain_hook(ns_window: *mut AnyObject) {
        if CONSTRAIN_HOOKED.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        unsafe {
            let cls = objc2::ffi::object_getClass(ns_window) as *mut AnyClass;
            if cls.is_null() {
                return;
            }
            let super_cls = objc2::ffi::class_getSuperclass(cls);
            if !super_cls.is_null()
                && let Some(method) =
                    (*super_cls).instance_method(sel!(constrainFrameRect:toScreen:))
            {
                ORIG_CONSTRAIN_IMP.store(
                    method.implementation() as usize,
                    std::sync::atomic::Ordering::Release,
                );
            }
            let imp: Imp = std::mem::transmute::<
                extern "C" fn(*mut AnyObject, Sel, CGRect, *mut AnyObject) -> CGRect,
                Imp,
            >(constrain_frame_rect);
            let _ = objc2::ffi::class_addMethod(
                cls,
                sel!(constrainFrameRect:toScreen:),
                imp,
                c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@".as_ptr(),
            );
        }
    }

    /// Returns `true` when AppKit's current event is a multi-click mouse event
    /// (`clickCount >= 2`) from the unified titlebar gesture, NOT a button or
    /// menu item click.
    unsafe fn is_native_titlebar_double_click(sender: *mut AnyObject) -> bool {
        if ALLOW_PROGRAMMATIC_ZOOM.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        unsafe {
            // Never interfere with the green traffic light button or Window menu items.
            if !sender.is_null() {
                if let Some(btn_cls) = AnyClass::get(c"NSButton") {
                    let is_btn: Bool = msg_send![sender, isKindOfClass: btn_cls];
                    if is_btn.as_bool() {
                        return false;
                    }
                }
                if let Some(item_cls) = AnyClass::get(c"NSMenuItem") {
                    let is_item: Bool = msg_send![sender, isKindOfClass: item_cls];
                    if is_item.as_bool() {
                        return false;
                    }
                }
            }
            let Some(ns_app) = shared_ns_app() else {
                return false;
            };
            let event: *mut AnyObject = msg_send![ns_app, currentEvent];
            if event.is_null() {
                return false;
            }
            // NSEventTypeLeftMouseDown = 1, NSEventTypeLeftMouseUp = 2
            let event_type: usize = msg_send![event, type];
            if event_type != 1 && event_type != 2 {
                return false;
            }
            let click_count: isize = msg_send![event, clickCount];
            click_count >= 2
        }
    }

    extern "C" fn guarded_zoom(this: *mut AnyObject, cmd: Sel, sender: *mut AnyObject) {
        if unsafe { is_native_titlebar_double_click(sender) } {
            return;
        }
        let orig = ORIG_ZOOM_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, sender);
        }
    }

    extern "C" fn guarded_perform_zoom(this: *mut AnyObject, cmd: Sel, sender: *mut AnyObject) {
        if unsafe { is_native_titlebar_double_click(sender) } {
            return;
        }
        let orig = ORIG_PERFORM_ZOOM_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, sender);
        }
    }

    extern "C" fn guarded_zoom_fill(this: *mut AnyObject, cmd: Sel, sender: *mut AnyObject) {
        if unsafe { is_native_titlebar_double_click(sender) } {
            return;
        }
        let orig = ORIG_ZOOM_FILL_IMP.load(std::sync::atomic::Ordering::Acquire);
        if orig != 0 {
            let f: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                unsafe { std::mem::transmute(orig) };
            f(this, cmd, sender);
        }
    }

    /// Suppresses AppKit's blind native titlebar double-click zoom on the empty
    /// unified `NSToolbar` so rapid clicks on iced toolbar buttons (e.g. Rotate)
    /// never accidentally maximize/restore the window. Blank titlebar double-click
    /// continues to work cleanly via `WindowDragArea` -> `toggle_zoom_programmatic`.
    unsafe fn ensure_zoom_hook(ns_window: *mut AnyObject) {
        if ZOOM_HOOKED.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        unsafe {
            let cls = objc2::ffi::object_getClass(ns_window) as *mut AnyClass;
            if cls.is_null() {
                return;
            }
            let super_cls = objc2::ffi::class_getSuperclass(cls);
            if super_cls.is_null() {
                return;
            }
            let hooks: [(
                Sel,
                &std::sync::atomic::AtomicUsize,
                extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            ); 3] = [
                (sel!(zoom:), &ORIG_ZOOM_IMP, guarded_zoom),
                (
                    sel!(performZoom:),
                    &ORIG_PERFORM_ZOOM_IMP,
                    guarded_perform_zoom,
                ),
                (sel!(_zoomFill:), &ORIG_ZOOM_FILL_IMP, guarded_zoom_fill),
            ];
            for (selector, slot, handler) in hooks {
                if let Some(method) = (*super_cls).instance_method(selector) {
                    slot.store(
                        method.implementation() as usize,
                        std::sync::atomic::Ordering::Release,
                    );
                    let imp: Imp = std::mem::transmute::<
                        extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
                        Imp,
                    >(handler);
                    let _ = objc2::ffi::class_addMethod(cls, selector, imp, c"v@:@".as_ptr());
                }
            }
        }
    }

    pub fn set_movable(window: &dyn window::Window, _movable: bool) {
        // Keep blind native titlebar dragging disabled; explicit blank-chrome
        // dragging is handled by `drag_window()` via `WindowDragArea`.
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };
        unsafe {
            let _: () = msg_send![ns_window, setMovable: Bool::NO];
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn drag_window(window: &dyn window::Window) {
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };
        let Some(ns_app) = (unsafe { shared_ns_app() }) else {
            return;
        };
        unsafe {
            let event: *mut AnyObject = msg_send![ns_app, currentEvent];
            if event.is_null() {
                return;
            }
            let _: () = msg_send![ns_window, setMovable: Bool::YES];
            let _: () = msg_send![ns_window, performWindowDragWithEvent: event];
            let _: () = msg_send![ns_window, setMovable: Bool::NO];
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn maximize_if_needed(window: &dyn window::Window) {
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };
        let zoomed: Bool = unsafe { msg_send![ns_window, isZoomed] };
        if !zoomed.as_bool() {
            toggle_zoom_programmatic(window);
        }
    }

    pub fn toggle_zoom_programmatic(window: &dyn window::Window) {
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };
        ALLOW_PROGRAMMATIC_ZOOM.store(true, std::sync::atomic::Ordering::Release);
        unsafe {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![ns_window, zoom: nil];
        }
        ALLOW_PROGRAMMATIC_ZOOM.store(false, std::sync::atomic::Ordering::Release);
    }

    unsafe fn ns_view_from(window: &dyn window::Window) -> Option<*mut AnyObject> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let ns_view = appkit.ns_view.as_ptr().cast::<AnyObject>();
        (!ns_view.is_null()).then_some(ns_view)
    }

    unsafe fn ns_window_from(window: &dyn window::Window) -> Option<*mut AnyObject> {
        let ns_view = unsafe { ns_view_from(window)? };
        let ns_window: *mut AnyObject = unsafe { msg_send![ns_view, window] };
        (!ns_window.is_null()).then_some(ns_window)
    }

    unsafe fn shared_ns_app() -> Option<*mut AnyObject> {
        let app_cls = AnyClass::get(c"NSApplication")?;
        let ns_app: *mut AnyObject = unsafe { msg_send![app_cls, sharedApplication] };
        (!ns_app.is_null()).then_some(ns_app)
    }

    unsafe fn attach_unified_toolbar(ns_window: *mut AnyObject) {
        if ns_window.is_null() {
            return;
        }
        unsafe {
            let existing_toolbar: *mut AnyObject = msg_send![ns_window, toolbar];
            if existing_toolbar.is_null()
                && let (Some(toolbar_cls), Some(string_cls)) =
                    (AnyClass::get(c"NSToolbar"), AnyClass::get(c"NSString"))
            {
                let id_ptr: *const c_char = c"FolioFlowUnifiedToolbar".as_ptr();
                let identifier: *mut AnyObject =
                    msg_send![string_cls, stringWithUTF8String: id_ptr];
                if !identifier.is_null() {
                    let alloc: *mut AnyObject = msg_send![toolbar_cls, alloc];
                    let toolbar: *mut AnyObject = msg_send![alloc, initWithIdentifier: identifier];
                    if !toolbar.is_null() {
                        let _: () = msg_send![toolbar, setShowsBaselineSeparator: Bool::NO];
                        let _: () = msg_send![ns_window, setToolbar: toolbar];
                        let _: () = msg_send![toolbar, release];
                    }
                }
            }
            let _: () = msg_send![ns_window, setToolbarStyle: NS_WINDOW_TOOLBAR_STYLE_UNIFIED];
            let _: () = msg_send![ns_window, setTitlebarAppearsTransparent: Bool::YES];
            let _: () = msg_send![ns_window, setTitleVisibility: NS_WINDOW_TITLE_HIDDEN];
            // Disable AppKit's blind native titlebar drag over the 52pt unified toolbar
            // band so dragging Iced controls (e.g. zoom/grid sliders) never drags the
            // window. Blank-space dragging is routed explicitly via `drag_window()`.
            let _: () = msg_send![ns_window, setMovable: Bool::NO];
        }
    }

    unsafe fn detach_toolbar(ns_window: *mut AnyObject) {
        if ns_window.is_null() {
            return;
        }
        unsafe {
            let existing_toolbar: *mut AnyObject = msg_send![ns_window, toolbar];
            if !existing_toolbar.is_null() {
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![ns_window, setToolbar: nil];
            }
            let _: () = msg_send![ns_window, setTitlebarAppearsTransparent: Bool::YES];
        }
    }

    extern "C" fn on_will_enter_fullscreen(
        _this: *mut AnyObject,
        _cmd: Sel,
        notification: *mut AnyObject,
    ) {
        if notification.is_null() {
            return;
        }
        // SAFETY: `notification` is an `NSNotification` whose object is the `NSWindow`.
        unsafe {
            let ns_window: *mut AnyObject = msg_send![notification, object];
            // Detach the empty unified `NSToolbar` before entering macOS native
            // full screen so AppKit does not spawn an empty `NSToolbarFullScreenWindow`
            // bar that covers our top chrome.
            detach_toolbar(ns_window);
        }
    }

    extern "C" fn on_did_exit_fullscreen(
        _this: *mut AnyObject,
        _cmd: Sel,
        notification: *mut AnyObject,
    ) {
        if notification.is_null() || is_presenting_borderless() {
            return;
        }
        // SAFETY: `notification` is an `NSNotification` whose object is the `NSWindow`.
        unsafe {
            let ns_window: *mut AnyObject = msg_send![notification, object];
            attach_unified_toolbar(ns_window);
        }
    }

    extern "C" fn on_app_will_resign_active(
        _this: *mut AnyObject,
        _cmd: Sel,
        _notification: *mut AnyObject,
    ) {
        let Some(state) = PRESENTATION_STATE.lock().ok().and_then(|guard| *guard) else {
            return;
        };
        if state.was_native_fullscreen {
            return;
        }
        // SAFETY: main-thread AppKit notification; lower the borderless
        // presentation window so `Cmd+Tab` cleanly reveals the newly active app.
        unsafe {
            let ns_window = state.ns_window as *mut AnyObject;
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, setLevel: state.level];
            }
            if let Some(ns_app) = shared_ns_app() {
                let _: () = msg_send![ns_app, setPresentationOptions: state.presentation_options];
            }
        }
    }

    extern "C" fn on_app_did_become_active(
        _this: *mut AnyObject,
        _cmd: Sel,
        _notification: *mut AnyObject,
    ) {
        let Some(state) = PRESENTATION_STATE.lock().ok().and_then(|guard| *guard) else {
            return;
        };
        if state.was_native_fullscreen {
            return;
        }
        // SAFETY: main-thread AppKit notification; raise the presentation window
        // back above the menu bar and Dock when the user switches back.
        unsafe {
            let ns_window = state.ns_window as *mut AnyObject;
            if let Some(ns_app) = shared_ns_app() {
                let opts = NS_APP_PRESENTATION_HIDE_DOCK | NS_APP_PRESENTATION_HIDE_MENU_BAR;
                let _: () = msg_send![ns_app, setPresentationOptions: opts];
            }
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, setLevel: NS_PRESENTATION_WINDOW_LEVEL];
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![ns_window, makeKeyAndOrderFront: nil];
            }
        }
    }

    unsafe fn observer_instance() -> *mut AnyObject {
        WINDOW_OBSERVER
            .get_or_init(|| unsafe {
                let cls = if let Some(existing) = AnyClass::get(c"FolioFlowWindowObserver") {
                    existing
                } else {
                    let super_cls = AnyClass::get(c"NSObject").expect("NSObject class");
                    let mut builder = ClassBuilder::new(c"FolioFlowWindowObserver", super_cls)
                        .expect("FolioFlowWindowObserver class builder");
                    let enter_imp: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                        on_will_enter_fullscreen;
                    let exit_imp: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                        on_did_exit_fullscreen;
                    let resign_imp: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                        on_app_will_resign_active;
                    let active_imp: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) =
                        on_app_did_become_active;
                    builder.add_method(sel!(windowWillEnterFullScreen:), enter_imp);
                    builder.add_method(sel!(windowDidExitFullScreen:), exit_imp);
                    builder.add_method(sel!(applicationWillResignActive:), resign_imp);
                    builder.add_method(sel!(applicationDidBecomeActive:), active_imp);
                    builder.register()
                };
                let obj: *mut AnyObject = msg_send![cls, new];
                ObserverPtr(obj)
            })
            .0
    }

    unsafe fn ensure_observers(ns_window: *mut AnyObject) {
        let observer = unsafe { observer_instance() };
        let (Some(center_cls), Some(string_cls)) = (
            AnyClass::get(c"NSNotificationCenter"),
            AnyClass::get(c"NSString"),
        ) else {
            return;
        };
        let center: *mut AnyObject = unsafe { msg_send![center_cls, defaultCenter] };
        if center.is_null() {
            return;
        }

        let key = ns_window as usize;
        let register_window = OBSERVED_WINDOWS
            .lock()
            .map(|mut observed| {
                if observed.contains(&key) {
                    false
                } else {
                    observed.push(key);
                    true
                }
            })
            .unwrap_or(false);

        if register_window {
            unsafe {
                let enter_name: *mut AnyObject = msg_send![
                    string_cls,
                    stringWithUTF8String: c"NSWindowWillEnterFullScreenNotification".as_ptr()
                ];
                let exit_name: *mut AnyObject = msg_send![
                    string_cls,
                    stringWithUTF8String: c"NSWindowDidExitFullScreenNotification".as_ptr()
                ];
                let _: () = msg_send![
                    center,
                    addObserver: observer,
                    selector: sel!(windowWillEnterFullScreen:),
                    name: enter_name,
                    object: ns_window
                ];
                let _: () = msg_send![
                    center,
                    addObserver: observer,
                    selector: sel!(windowDidExitFullScreen:),
                    name: exit_name,
                    object: ns_window
                ];
            }
        }

        if !APP_OBSERVED.swap(true, std::sync::atomic::Ordering::AcqRel)
            && let Some(ns_app) = unsafe { shared_ns_app() }
        {
            unsafe {
                let resign_name: *mut AnyObject = msg_send![
                    string_cls,
                    stringWithUTF8String: c"NSApplicationWillResignActiveNotification".as_ptr()
                ];
                let active_name: *mut AnyObject = msg_send![
                    string_cls,
                    stringWithUTF8String: c"NSApplicationDidBecomeActiveNotification".as_ptr()
                ];
                let _: () = msg_send![
                    center,
                    addObserver: observer,
                    selector: sel!(applicationWillResignActive:),
                    name: resign_name,
                    object: ns_app
                ];
                let _: () = msg_send![
                    center,
                    addObserver: observer,
                    selector: sel!(applicationDidBecomeActive:),
                    name: active_name,
                    object: ns_app
                ];
            }
        }
    }

    /// Keynote-style same-Space borderless presentation: covers the current
    /// screen instantaneously without creating a new Mission Control Space or
    /// triggering the macOS slide-over transition.
    pub fn enter_presentation(window: &dyn window::Window) {
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };
        let Some(ns_app) = (unsafe { shared_ns_app() }) else {
            return;
        };
        if PRESENTATION_STATE
            .lock()
            .ok()
            .is_some_and(|guard| guard.is_some())
        {
            return;
        }

        unsafe {
            ensure_observers(ns_window);
            ensure_constrain_hook(ns_window);
            ensure_zoom_hook(ns_window);

            let style_mask: usize = msg_send![ns_window, styleMask];
            let was_native_fullscreen = (style_mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN) != 0;
            let frame: CGRect = msg_send![ns_window, frame];
            let level: isize = msg_send![ns_window, level];
            let has_shadow: Bool = msg_send![ns_window, hasShadow];
            let presentation_options: usize = msg_send![ns_app, presentationOptions];

            if let Ok(mut guard) = PRESENTATION_STATE.lock() {
                *guard = Some(PresentationRestore {
                    ns_window: ns_window as usize,
                    was_native_fullscreen,
                    frame,
                    style_mask,
                    level,
                    has_shadow: has_shadow.as_bool(),
                    presentation_options,
                });
            }

            if was_native_fullscreen {
                // Already filling its Space with toolbar detached; stay in place
                // so exiting presentation keeps the user in native full screen.
                return;
            }

            let mut screen: *mut AnyObject = msg_send![ns_window, screen];
            if screen.is_null()
                && let Some(screen_cls) = AnyClass::get(c"NSScreen")
            {
                screen = msg_send![screen_cls, mainScreen];
            }
            if screen.is_null() {
                return;
            }
            let screen_frame: CGRect = msg_send![screen, frame];

            detach_toolbar(ns_window);
            let _: () = msg_send![ns_window, setStyleMask: NS_WINDOW_STYLE_MASK_BORDERLESS];
            let _: () = msg_send![ns_window, setHasShadow: Bool::NO];
            let _: () = msg_send![ns_window, setMovable: Bool::NO];
            let opts = NS_APP_PRESENTATION_HIDE_DOCK | NS_APP_PRESENTATION_HIDE_MENU_BAR;
            let _: () = msg_send![ns_app, setPresentationOptions: opts];
            let _: () = msg_send![ns_window, setLevel: NS_PRESENTATION_WINDOW_LEVEL];
            let _: () = msg_send![
                ns_window,
                setFrame: screen_frame,
                display: Bool::YES,
                animate: Bool::NO
            ];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![ns_window, makeKeyAndOrderFront: nil];
        }
    }

    pub fn exit_presentation(window: &dyn window::Window) {
        let saved = PRESENTATION_STATE
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        let Some(saved) = saved else {
            return;
        };
        if saved.was_native_fullscreen {
            return;
        }
        let ns_window =
            unsafe { ns_window_from(window) }.unwrap_or(saved.ns_window as *mut AnyObject);
        if ns_window.is_null() {
            return;
        }

        unsafe {
            if let Some(ns_app) = shared_ns_app() {
                let _: () = msg_send![ns_app, setPresentationOptions: saved.presentation_options];
            }
            let _: () = msg_send![ns_window, setLevel: saved.level];
            let _: () = msg_send![ns_window, setHasShadow: Bool::new(saved.has_shadow)];
            let _: () = msg_send![ns_window, setMovable: Bool::YES];
            let _: () = msg_send![ns_window, setStyleMask: saved.style_mask];
            // Changing `styleMask` back from borderless resets titlebar visibility
            // flags and detaches the toolbar, so restore our unified chrome settings.
            attach_unified_toolbar(ns_window);
            let _: () = msg_send![
                ns_window,
                setFrame: saved.frame,
                display: Bool::YES,
                animate: Bool::NO
            ];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![ns_window, makeKeyAndOrderFront: nil];
        }
    }

    /// Maps an AppKit `NSView` local point into Iced's top-left logical coordinate space.
    pub(super) fn view_point_to_logical(
        view_pt: CGPoint,
        bounds: CGRect,
        is_flipped: bool,
    ) -> iced::Point {
        let x = (view_pt.x - bounds.origin.x) as f32;
        let local_y = view_pt.y - bounds.origin.y;
        let y = if is_flipped {
            local_y as f32
        } else {
            (bounds.size.height - local_y) as f32
        };
        iced::Point::new(x, y)
    }

    /// Queries the current global pointer position via AppKit and converts it
    /// into logical client coordinates relative to `window`'s content `NSView`.
    pub fn cursor_position(window: &dyn window::Window) -> Option<iced::Point> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let ns_view = appkit.ns_view.as_ptr().cast::<AnyObject>();
        if ns_view.is_null() {
            return None;
        }
        let event_cls = AnyClass::get(c"NSEvent")?;
        // SAFETY: `ns_view` is a live `NSView` borrowed from Iced on the AppKit main thread.
        unsafe {
            let ns_window: *mut AnyObject = msg_send![ns_view, window];
            if ns_window.is_null() {
                return None;
            }
            let screen_pt: CGPoint = msg_send![event_cls, mouseLocation];
            let window_pt: CGPoint = msg_send![ns_window, convertPointFromScreen: screen_pt];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let view_pt: CGPoint = msg_send![ns_view, convertPoint: window_pt, fromView: nil];
            let bounds: CGRect = msg_send![ns_view, bounds];
            let is_flipped: Bool = msg_send![ns_view, isFlipped];
            Some(view_point_to_logical(view_pt, bounds, is_flipped.as_bool()))
        }
    }

    pub fn configure_window(window: &dyn window::Window, dark: bool) {
        let Some(ns_view) = (unsafe { ns_view_from(window) }) else {
            return;
        };
        let Some(ns_window) = (unsafe { ns_window_from(window) }) else {
            return;
        };

        // SAFETY: `ns_view` and `ns_window` are live AppKit objects on the main thread.
        unsafe {
            ensure_trackpad_hooks(ns_view);
            ensure_observers(ns_window);
            ensure_constrain_hook(ns_window);
            ensure_zoom_hook(ns_window);
            // Never let macOS AppKit inject a native window tab bar on top of
            // Folio Flow's own floating tab bar (even when System Settings ->
            // "Prefer tabs when opening documents" is set to Always).
            let _: () = msg_send![ns_window, setTabbingMode: NS_WINDOW_TABBING_MODE_DISALLOWED];

            let style_mask: usize = msg_send![ns_window, styleMask];
            if (style_mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN) != 0 || is_presenting_borderless() {
                detach_toolbar(ns_window);
            } else {
                attach_unified_toolbar(ns_window);
            }

            if let (Some(appearance_cls), Some(string_cls)) =
                (AnyClass::get(c"NSAppearance"), AnyClass::get(c"NSString"))
            {
                let name_ptr: *const c_char = if dark {
                    c"NSAppearanceNameDarkAqua".as_ptr()
                } else {
                    c"NSAppearanceNameAqua".as_ptr()
                };
                let name: *mut AnyObject = msg_send![string_cls, stringWithUTF8String: name_ptr];
                if !name.is_null() {
                    let appearance: *mut AnyObject =
                        msg_send![appearance_cls, appearanceNamed: name];
                    if !appearance.is_null() {
                        let _: () = msg_send![ns_window, setAppearance: appearance];
                    }
                }
            }
        }
    }

    pub fn activate_foreground(window: &dyn window::Window) {
        unsafe {
            if let Some(app_cls) = AnyClass::get(c"NSApplication") {
                let ns_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
                if !ns_app.is_null() {
                    let _: () = msg_send![ns_app, activateIgnoringOtherApps: Bool::YES];
                }
            }
            if let Some(ns_window) = ns_window_from(window) {
                let _: () =
                    msg_send![ns_window, makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()];
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn macos_cursor_position(window: &dyn window::Window) -> Option<iced::Point> {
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

pub(super) fn maximize_on_boot_task(target: window::Id) -> Task<Message> {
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

pub(super) fn drag_window_task(target: window::Id) -> Task<Message> {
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

pub(super) fn apply_grabbing_cursor_task(_target: window::Id) -> Task<Message> {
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
fn rasterize_custom_cursor(cursor: CustomCursor, pixels: u32) -> Option<resvg::tiny_skia::Pixmap> {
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
pub(super) fn set_frame_resize_enabled(target: window::Id, enabled: bool) -> Task<Message> {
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
    if unsafe { SetWindowSubclass(hwnd, Some(frame_subclass), FRAME_SUBCLASS_ID, 0) }.as_bool() {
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
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        // Guard against `winit` scaling a window larger than the target monitor's
        // work area when dragged across monitors with different resolutions/DPIs.
        unsafe {
            if !IsZoomed(hwnd).as_bool() {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok()
                    && let Some(work) = work_area_for(&rect)
                {
                    let w = rect.right - rect.left;
                    let h = rect.bottom - rect.top;
                    let max_w = (work.right - work.left).max(560);
                    let max_h = (work.bottom - work.top).max(380);
                    if w > max_w || h > max_h {
                        let clamped_w = w.min(max_w);
                        let clamped_h = h.min(max_h);
                        let x = rect
                            .left
                            .clamp(work.left, (work.right - clamped_w).max(work.left));
                        let y = rect
                            .top
                            .clamp(work.top, (work.bottom - clamped_h).max(work.top));
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            x,
                            y,
                            clamped_w,
                            clamped_h,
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

pub(super) fn raise_to_front(window: &dyn window::Window) {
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
fn work_area_for(
    rect: &windows::Win32::Foundation::RECT,
) -> Option<windows::Win32::Foundation::RECT> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };

    unsafe {
        let monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some(info.rcWork)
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
    use super::{CustomCursor, rasterize_custom_cursor};

    #[test]
    fn custom_cursor_svgs_rasterize_with_white_halo_and_dark_core() {
        let cursors = [
            CustomCursor::Grabbing,
            CustomCursor::OpenCrosshair,
            CustomCursor::PencilNew,
            CustomCursor::PencilStraight,
            CustomCursor::BubbleCrosshair,
            CustomCursor::SelectionArrow,
            CustomCursor::SelectionMove,
            CustomCursor::SelectionCopy,
            CustomCursor::TypeWidget,
            CustomCursor::PointerCopy,
            CustomCursor::HighlightBrush,
        ];
        for cursor in cursors {
            for size in [32_u32, 48_u32] {
                let pixmap = rasterize_custom_cursor(cursor, size)
                    .unwrap_or_else(|| panic!("cursor {cursor:?} failed at size {size}"));
                assert_eq!(pixmap.width(), size);
                assert_eq!(pixmap.height(), size);
                let mut white = 0usize;
                let mut dark = 0usize;
                let mut transparent = 0usize;
                for px in pixmap.data().as_chunks::<4>().0 {
                    match px {
                        [_, _, _, 0] => transparent += 1,
                        [r, g, b, a] if *a > 240 && *r > 240 && *g > 240 && *b > 240 => white += 1,
                        [r, g, b, a] if *a > 240 && *r < 40 && *g < 40 && *b < 40 => dark += 1,
                        _ => {}
                    }
                }
                assert!(white > 15, "{cursor:?} size {size}: white={white}");
                assert!(dark > 15, "{cursor:?} size {size}: dark={dark}");
                assert!(
                    transparent > 100,
                    "{cursor:?} size {size}: transparent={transparent}"
                );
            }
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

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_view_point_converts_both_flipped_and_bottom_left_coordinates() {
        use super::macos;
        let bounds = macos::CGRect {
            origin: macos::CGPoint { x: 0.0, y: 0.0 },
            size: macos::CGSize {
                width: 1200.0,
                height: 800.0,
            },
        };
        let top_left_unflipped =
            macos::view_point_to_logical(macos::CGPoint { x: 120.0, y: 740.0 }, bounds, false);
        assert_eq!(top_left_unflipped, iced::Point::new(120.0, 60.0));

        let top_left_flipped =
            macos::view_point_to_logical(macos::CGPoint { x: 120.0, y: 60.0 }, bounds, true);
        assert_eq!(top_left_flipped, iced::Point::new(120.0, 60.0));
    }

    #[test]
    fn accent_border_is_left_to_the_system_frame() {
        let app = 0x00C8_C4C0;
        assert_eq!(
            super::border_color_with_accent(app, Some(1)),
            super::SYSTEM_BORDER
        );
        assert_eq!(super::border_color_with_accent(app, Some(0)), app);
        assert_eq!(super::border_color_with_accent(app, None), app);
    }
}
