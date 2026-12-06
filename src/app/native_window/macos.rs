//! AppKit window chrome, trackpad gestures, and presentation.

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
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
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
static CONSTRAIN_HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ORIG_CONSTRAIN_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ZOOM_HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ORIG_ZOOM_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ORIG_PERFORM_ZOOM_IMP: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static ORIG_ZOOM_FILL_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ALLOW_PROGRAMMATIC_ZOOM: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PRESENTATION_STATE: Mutex<Option<PresentationRestore>> = Mutex::new(None);
type TrackpadSink = Box<dyn Fn(super::TrackpadGesture) + Send + Sync>;
static TRACKPAD_SINK: Mutex<Option<TrackpadSink>> = Mutex::new(None);
static TRACKPAD_HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ORIG_MAGNIFY_IMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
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

extern "C" fn trackpad_magnify_with_event(this: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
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

extern "C" fn trackpad_rotate_with_event(this: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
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
                let direct_ended = (phase & (NS_EVENT_PHASE_ENDED | NS_EVENT_PHASE_CANCELLED)) != 0;
                let momentum_ended =
                    (momentum_phase & (NS_EVENT_PHASE_ENDED | NS_EVENT_PHASE_CANCELLED)) != 0;
                if direct_ended {
                    emit_trackpad_gesture(super::TrackpadGesture::ScrollEnded { momentum: false });
                } else if momentum_ended {
                    SCROLL_PHASE_KIND.store(0, std::sync::atomic::Ordering::Release);
                    emit_trackpad_gesture(super::TrackpadGesture::ScrollEnded { momentum: true });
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
            let prev = objc2::ffi::class_replaceMethod(cls, selector, new_imp, c"v@:@".as_ptr());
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
            && let Some(method) = (*super_cls).instance_method(sel!(constrainFrameRect:toScreen:))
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

pub(super) unsafe fn ns_window_from(window: &dyn window::Window) -> Option<*mut AnyObject> {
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
            let identifier: *mut AnyObject = msg_send![string_cls, stringWithUTF8String: id_ptr];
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
    let ns_window = unsafe { ns_window_from(window) }.unwrap_or(saved.ns_window as *mut AnyObject);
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
                let appearance: *mut AnyObject = msg_send![appearance_cls, appearanceNamed: name];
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
