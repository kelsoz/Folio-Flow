//! Native macOS application menu bar (`NSMenu`) with live bilingual switching
//! and dynamic enable/check state synchronization.

use std::path::PathBuf;

use crate::i18n::Language;
#[cfg(any(target_os = "macos", test))]
use crate::preferences::MAX_RECENT_FILES;

use super::ViewMode;

#[cfg(any(target_os = "macos", test))]
const RECENT_TAG_BASE: isize = 100;

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    About,
    Settings,
    Quit,
    NewTab,
    Open,
    OpenRecent(usize),
    ClearRecent,
    Save,
    SaveAs,
    CloseTab,
    Export,
    Compact,
    MergeDocuments,
    Print,
    Undo,
    Redo,
    Find,
    FindNext,
    FindPrev,
    RotateLeft,
    RotateRight,
    Extract,
    DeletePages,
    ToggleSidebar,
    SinglePage,
    DoublePage,
    Organizer,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FitWidth,
    FitPage,
    NavigateBack,
    NavigateForward,
    ToggleImmersive,
    StartPresentation,
    MergeAllWindows,
}

impl MenuCommand {
    /// Single source of truth mapping stateless menu commands to `App` messages.
    pub(super) fn into_message(self) -> Option<super::Message> {
        use super::{Message, WindowAction};
        use crate::ui::viewer::Fit;
        match self {
            Self::About => Some(Message::ShowAbout),
            Self::Settings => Some(Message::ShowSettings),
            Self::Quit => Some(Message::WindowAction(WindowAction::Close)),
            Self::NewTab => Some(Message::Tabs(crate::ui::tabs::Message::New)),
            Self::CloseTab => Some(Message::Tabs(crate::ui::tabs::Message::CloseActive)),
            Self::Open => Some(Message::OpenDialog),
            Self::ClearRecent => Some(Message::ClearRecentFiles),
            Self::Save => Some(Message::Save),
            Self::SaveAs => Some(Message::SaveAs),
            Self::Export => Some(Message::Export),
            Self::Compact => Some(Message::Compact),
            Self::MergeDocuments => Some(Message::MergeDocuments),
            Self::Print => Some(Message::Print),
            Self::Undo => Some(Message::Undo),
            Self::Redo => Some(Message::Redo),
            Self::Find => Some(Message::Find(crate::app::FindMessage::Open)),
            Self::FindNext => Some(Message::Find(crate::app::FindMessage::Step(1))),
            Self::FindPrev => Some(Message::Find(crate::app::FindMessage::Step(-1))),
            Self::RotateLeft => Some(Message::Rotate(-1)),
            Self::RotateRight => Some(Message::Rotate(1)),
            Self::Extract => Some(Message::Extract),
            Self::DeletePages => Some(Message::DeletePages),
            Self::ToggleSidebar => Some(Message::ToggleSidebar),
            Self::SinglePage => Some(Message::SetReadingLayout(false)),
            Self::DoublePage => Some(Message::SetReadingLayout(true)),
            Self::Organizer => Some(Message::SetView(ViewMode::Organizer)),
            Self::ZoomIn => Some(Message::ZoomStep(1)),
            Self::ZoomOut => Some(Message::ZoomStep(-1)),
            Self::ZoomReset => Some(Message::ZoomReset),
            Self::FitWidth => Some(Message::Fit(Fit::Width)),
            Self::FitPage => Some(Message::Fit(Fit::Page)),
            Self::NavigateBack => Some(Message::NavigateBack),
            Self::NavigateForward => Some(Message::NavigateForward),
            Self::ToggleImmersive => Some(Message::ToggleImmersive),
            Self::MergeAllWindows => Some(Message::MergeAllWindows),
            Self::OpenRecent(_) | Self::StartPresentation => None,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn to_tag(self) -> isize {
        match self {
            Self::About => 1,
            Self::Settings => 2,
            Self::Quit => 3,
            Self::NewTab => 18,
            Self::Open => 10,
            Self::Save => 11,
            Self::SaveAs => 12,
            Self::CloseTab => 13,
            Self::Export => 14,
            Self::Compact => 15,
            Self::Print => 16,
            Self::ClearRecent => 17,
            Self::Undo => 20,
            Self::Redo => 21,
            Self::Find => 22,
            Self::FindNext => 23,
            Self::FindPrev => 24,
            Self::RotateLeft => 25,
            Self::RotateRight => 26,
            Self::Extract => 27,
            Self::DeletePages => 28,
            Self::ToggleSidebar => 30,
            Self::SinglePage => 31,
            Self::DoublePage => 32,
            Self::Organizer => 33,
            Self::ZoomIn => 34,
            Self::ZoomOut => 35,
            Self::ZoomReset => 36,
            Self::FitWidth => 37,
            Self::FitPage => 38,
            Self::NavigateBack => 39,
            Self::NavigateForward => 40,
            Self::ToggleImmersive => 41,
            Self::StartPresentation => 42,
            Self::MergeAllWindows => 43,
            Self::MergeDocuments => 44,
            Self::OpenRecent(index) => RECENT_TAG_BASE + index as isize,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn from_tag(tag: isize) -> Option<Self> {
        if tag >= RECENT_TAG_BASE {
            let index = (tag - RECENT_TAG_BASE) as usize;
            return (index < MAX_RECENT_FILES).then_some(Self::OpenRecent(index));
        }
        Some(match tag {
            1 => Self::About,
            2 => Self::Settings,
            3 => Self::Quit,
            18 => Self::NewTab,
            10 => Self::Open,
            11 => Self::Save,
            12 => Self::SaveAs,
            13 => Self::CloseTab,
            14 => Self::Export,
            15 => Self::Compact,
            16 => Self::Print,
            17 => Self::ClearRecent,
            20 => Self::Undo,
            21 => Self::Redo,
            22 => Self::Find,
            23 => Self::FindNext,
            24 => Self::FindPrev,
            25 => Self::RotateLeft,
            26 => Self::RotateRight,
            27 => Self::Extract,
            28 => Self::DeletePages,
            30 => Self::ToggleSidebar,
            31 => Self::SinglePage,
            32 => Self::DoublePage,
            33 => Self::Organizer,
            34 => Self::ZoomIn,
            35 => Self::ZoomOut,
            36 => Self::ZoomReset,
            37 => Self::FitWidth,
            38 => Self::FitPage,
            39 => Self::NavigateBack,
            40 => Self::NavigateForward,
            41 => Self::ToggleImmersive,
            42 => Self::StartPresentation,
            43 => Self::MergeAllWindows,
            44 => Self::MergeDocuments,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuState {
    pub language: Language,
    pub can_close_tab: bool,
    pub has_document: bool,
    pub busy: bool,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_extract: bool,
    pub can_delete: bool,
    pub can_find_step: bool,
    pub sidebar_open: bool,
    pub view_mode: ViewMode,
    pub double_page: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub immersive: bool,
    pub presenting: bool,
    pub dialog_open: bool,
    pub can_merge_windows: bool,
    pub can_merge_documents: bool,
    pub recent_files: Vec<PathBuf>,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn item_enabled(cmd: MenuCommand, state: &MenuState) -> bool {
    let interactive = !state.dialog_open && !state.presenting;
    let doc_ready = interactive && state.has_document && !state.busy;
    let reader_ready = doc_ready && state.view_mode == ViewMode::Reader;

    match cmd {
        MenuCommand::About | MenuCommand::Settings => !state.presenting,
        MenuCommand::Quit => true,
        MenuCommand::NewTab | MenuCommand::Open => interactive && !state.busy,
        MenuCommand::OpenRecent(index) => {
            interactive && !state.busy && index < state.recent_files.len()
        }
        MenuCommand::ClearRecent => interactive && !state.recent_files.is_empty(),
        MenuCommand::Save => doc_ready && state.dirty,
        MenuCommand::CloseTab => interactive && state.can_close_tab,
        MenuCommand::SaveAs
        | MenuCommand::Export
        | MenuCommand::Compact
        | MenuCommand::Print
        | MenuCommand::Find
        | MenuCommand::StartPresentation => doc_ready,
        MenuCommand::Undo => doc_ready && state.can_undo,
        MenuCommand::Redo => doc_ready && state.can_redo,
        MenuCommand::FindNext | MenuCommand::FindPrev => reader_ready && state.can_find_step,
        MenuCommand::RotateLeft | MenuCommand::RotateRight => doc_ready && state.can_extract,
        MenuCommand::Extract => doc_ready && state.can_extract,
        MenuCommand::DeletePages => doc_ready && state.can_delete,
        MenuCommand::ToggleSidebar => {
            interactive && state.has_document && state.view_mode == ViewMode::Reader
        }
        MenuCommand::SinglePage | MenuCommand::DoublePage | MenuCommand::Organizer => {
            interactive && state.has_document
        }
        MenuCommand::ZoomIn
        | MenuCommand::ZoomOut
        | MenuCommand::ZoomReset
        | MenuCommand::FitWidth
        | MenuCommand::FitPage => reader_ready,
        MenuCommand::NavigateBack => reader_ready && state.can_back,
        MenuCommand::NavigateForward => reader_ready && state.can_forward,
        MenuCommand::ToggleImmersive => interactive && state.has_document,
        MenuCommand::MergeAllWindows => interactive && !state.busy && state.can_merge_windows,
        MenuCommand::MergeDocuments => doc_ready && state.can_merge_documents,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn item_checked(cmd: MenuCommand, state: &MenuState) -> bool {
    match cmd {
        MenuCommand::ToggleSidebar => state.sidebar_open,
        MenuCommand::SinglePage => {
            state.has_document && state.view_mode == ViewMode::Reader && !state.double_page
        }
        MenuCommand::DoublePage => {
            state.has_document && state.view_mode == ViewMode::Reader && state.double_page
        }
        MenuCommand::Organizer => state.has_document && state.view_mode == ViewMode::Organizer,
        MenuCommand::ToggleImmersive => state.immersive,
        _ => false,
    }
}

#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct MenuLabels {
    pub app: &'static str,
    pub about: &'static str,
    pub settings: &'static str,
    pub hide: &'static str,
    pub hide_others: &'static str,
    pub show_all: &'static str,
    pub quit: &'static str,

    pub file: &'static str,
    pub new_tab: &'static str,
    pub open: &'static str,
    pub open_recent: &'static str,
    pub no_recent: &'static str,
    pub clear_recent: &'static str,
    pub save: &'static str,
    pub save_as: &'static str,
    pub close_tab: &'static str,
    pub export: &'static str,
    pub compact: &'static str,
    pub merge_documents: &'static str,
    pub print: &'static str,

    pub edit: &'static str,
    pub undo: &'static str,
    pub redo: &'static str,
    pub find: &'static str,
    pub find_next: &'static str,
    pub find_prev: &'static str,
    pub rotate_left: &'static str,
    pub rotate_right: &'static str,
    pub extract: &'static str,
    pub delete_pages: &'static str,

    pub view: &'static str,
    pub sidebar: &'static str,
    pub single_page: &'static str,
    pub double_page: &'static str,
    pub organizer: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub actual_size: &'static str,
    pub fit_width: &'static str,
    pub fit_page: &'static str,
    pub back: &'static str,
    pub forward: &'static str,
    pub immersive: &'static str,
    pub presentation: &'static str,

    pub window: &'static str,
    pub minimize: &'static str,
    pub zoom_window: &'static str,
    pub full_screen: &'static str,
    pub merge_all_windows: &'static str,
    pub bring_all_to_front: &'static str,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn labels(language: Language) -> MenuLabels {
    MenuLabels {
        app: "Folio Flow",
        about: language.pick("关于 Folio Flow", "About Folio Flow"),
        settings: language.pick("设置…", "Settings…"),
        hide: language.pick("隐藏 Folio Flow", "Hide Folio Flow"),
        hide_others: language.pick("隐藏其他", "Hide Others"),
        show_all: language.pick("全部显示", "Show All"),
        quit: language.pick("退出 Folio Flow", "Quit Folio Flow"),

        file: language.pick("文件", "File"),
        new_tab: language.pick("新建标签页", "New Tab"),
        open: language.pick("打开…", "Open…"),
        open_recent: language.pick("最近打开", "Open Recent"),
        no_recent: language.pick("暂无最近打开的文档", "No Recent Documents"),
        clear_recent: language.pick("清除最近记录", "Clear Menu"),
        save: language.pick("保存", "Save"),
        save_as: language.pick("另存为…", "Save As…"),
        close_tab: language.pick("关闭标签页", "Close Tab"),
        export: language.pick("导出…", "Export…"),
        compact: language.pick("压缩 PDF…", "Compress PDF…"),
        merge_documents: language.pick("合并文档…", "Merge Documents…"),
        print: language.pick("打印…", "Print…"),

        edit: language.pick("编辑", "Edit"),
        undo: language.pick("撤销", "Undo"),
        redo: language.pick("重做", "Redo"),
        find: language.pick("查找…", "Find…"),
        find_next: language.pick("查找下一个", "Find Next"),
        find_prev: language.pick("查找上一个", "Find Previous"),
        rotate_left: language.pick("向左旋转", "Rotate Left"),
        rotate_right: language.pick("向右旋转", "Rotate Right"),
        extract: language.pick("提取页面…", "Extract Pages…"),
        delete_pages: language.pick("删除页面", "Delete Pages"),

        view: language.pick("视图", "View"),
        sidebar: language.pick("显示侧栏", "Show Sidebar"),
        single_page: language.pick("单页视图", "Single Page"),
        double_page: language.pick("双页视图", "Two Pages"),
        organizer: language.pick("页面编排", "Page Organizer"),
        zoom_in: language.pick("放大", "Zoom In"),
        zoom_out: language.pick("缩小", "Zoom Out"),
        actual_size: language.pick("实际大小", "Actual Size"),
        fit_width: language.pick("适合宽度", "Fit Width"),
        fit_page: language.pick("适合页面", "Fit Page"),
        back: language.pick("后退", "Back"),
        forward: language.pick("前进", "Forward"),
        immersive: language.pick("沉浸模式", "Immersive Mode"),
        presentation: language.pick("从当前页演示", "Start Presentation"),

        window: language.pick("窗口", "Window"),
        minimize: language.pick("最小化", "Minimize"),
        zoom_window: language.pick("缩放", "Zoom"),
        full_screen: language.pick("进入全屏幕", "Toggle Full Screen"),
        merge_all_windows: language.pick("合并所有窗口", "Merge All Windows"),
        bring_all_to_front: language.pick("全部置于前置", "Bring All to Front"),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CStr, CString, c_char};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel};
    use objc2::{msg_send, sel};

    use super::{Language, MenuCommand, MenuState, item_checked, item_enabled, labels};

    const MOD_SHIFT: usize = 1 << 17;
    const MOD_CONTROL: usize = 1 << 18;
    const MOD_OPTION: usize = 1 << 19;
    const MOD_COMMAND: usize = 1 << 20;
    const RECENT_SUBMENU_TAG: isize = 99;

    type Sink = Box<dyn Fn(MenuCommand) + Send + Sync>;
    type OpenFileSink = Box<dyn Fn(PathBuf) + Send + Sync>;
    static COMMAND_SINK: Mutex<Option<Sink>> = Mutex::new(None);
    static OPEN_FILE_SINK: Mutex<Option<OpenFileSink>> = Mutex::new(None);
    static PENDING_OPEN_PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static DELEGATE_OPEN_HOOKED: AtomicBool = AtomicBool::new(false);
    static INSTALLED_LANGUAGE: Mutex<Option<Language>> = Mutex::new(None);
    static INSTALLED_RECENT: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

    /// Raw pointer wrapper to store the singleton `FolioFlowMenuTarget`
    /// Objective-C object created on the main thread.
    struct TargetPtr(*mut AnyObject);
    // SAFETY: only accessed on the AppKit main thread inside `window::run`.
    unsafe impl Send for TargetPtr {}
    unsafe impl Sync for TargetPtr {}
    static MENU_TARGET: OnceLock<TargetPtr> = OnceLock::new();

    pub fn install_sink(sink: Sink) {
        if let Ok(mut guard) = COMMAND_SINK.lock() {
            *guard = Some(sink);
        }
    }

    pub fn install_open_file_handler(sink: OpenFileSink) {
        let pending = if let Ok(mut queue) = PENDING_OPEN_PATHS.lock() {
            std::mem::take(&mut *queue)
        } else {
            Vec::new()
        };
        for path in pending {
            sink(path);
        }
        if let Ok(mut guard) = OPEN_FILE_SINK.lock() {
            *guard = Some(sink);
        }
        // SAFETY: `App::boot` runs on the AppKit main thread right after winit
        // creates its `NSApplicationDelegate` and before `[NSApp run]` starts.
        unsafe { ensure_delegate_open_handlers() };
    }

    fn dispatch_open_path(path: PathBuf) {
        if let Ok(guard) = OPEN_FILE_SINK.lock()
            && let Some(sink) = guard.as_ref()
        {
            sink(path);
            return;
        }
        if let Ok(mut queue) = PENDING_OPEN_PATHS.lock() {
            queue.push(path);
        }
    }

    fn filter_open_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let existing: Vec<PathBuf> = paths.into_iter().filter(|path| path.exists()).collect();
        let supported: Vec<PathBuf> = existing
            .iter()
            .filter(|path| crate::formats::supported(path))
            .cloned()
            .collect();
        if !supported.is_empty() {
            supported
        } else {
            existing
        }
    }

    unsafe fn ns_string_to_pathbuf(ns_str: *mut AnyObject) -> Option<PathBuf> {
        if ns_str.is_null() {
            return None;
        }
        let utf8: *const c_char = unsafe { msg_send![ns_str, UTF8String] };
        if utf8.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(utf8) }.to_str().ok()?;
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    unsafe fn activate_app(ns_app: *mut AnyObject) {
        if !ns_app.is_null() {
            let _: () = unsafe { msg_send![ns_app, activateIgnoringOtherApps: Bool::YES] };
        }
    }

    extern "C" fn handle_open_urls(
        _this: *mut AnyObject,
        _cmd: Sel,
        ns_app: *mut AnyObject,
        urls: *mut AnyObject,
    ) {
        if urls.is_null() {
            return;
        }
        let mut paths = Vec::new();
        unsafe {
            let count: usize = msg_send![urls, count];
            for index in 0..count {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: index];
                if url.is_null() {
                    continue;
                }
                let is_file: Bool = msg_send![url, isFileURL];
                if !is_file.as_bool() {
                    continue;
                }
                let path_ns: *mut AnyObject = msg_send![url, path];
                if let Some(path) = ns_string_to_pathbuf(path_ns) {
                    paths.push(path);
                }
            }
            let open_paths = filter_open_paths(paths);
            if !open_paths.is_empty() {
                for path in open_paths {
                    dispatch_open_path(path);
                }
                activate_app(ns_app);
            }
        }
    }

    extern "C" fn handle_open_files(
        _this: *mut AnyObject,
        _cmd: Sel,
        ns_app: *mut AnyObject,
        filenames: *mut AnyObject,
    ) {
        let mut paths = Vec::new();
        unsafe {
            if !filenames.is_null() {
                let count: usize = msg_send![filenames, count];
                for index in 0..count {
                    let name_ns: *mut AnyObject = msg_send![filenames, objectAtIndex: index];
                    if let Some(path) = ns_string_to_pathbuf(name_ns) {
                        paths.push(path);
                    }
                }
            }
            let open_paths = filter_open_paths(paths);
            let handled = if !open_paths.is_empty() {
                for path in open_paths {
                    dispatch_open_path(path);
                }
                activate_app(ns_app);
                true
            } else {
                false
            };
            if !ns_app.is_null() {
                // NSApplicationDelegateReplySuccess = 0, NSApplicationDelegateReplyFailure = 2
                let reply: usize = if handled { 0 } else { 2 };
                let _: () = msg_send![ns_app, replyToOpenOrPrint: reply];
            }
        }
    }

    extern "C" fn handle_open_file(
        _this: *mut AnyObject,
        _cmd: Sel,
        ns_app: *mut AnyObject,
        filename: *mut AnyObject,
    ) -> Bool {
        unsafe {
            if let Some(path) = ns_string_to_pathbuf(filename) {
                dispatch_open_path(path);
                activate_app(ns_app);
                Bool::YES
            } else {
                Bool::NO
            }
        }
    }

    /// Attaches `application:openURLs:`, `application:openFiles:`, and
    /// `application:openFile:` to winit's `NSApplicationDelegate` so double-
    /// clicking a PDF in Finder, using "Open With", or dropping onto the Dock
    /// icon opens the document in Folio Flow instead of failing with AppKit's
    /// "cannot open files in the PDF document format" dialog.
    unsafe fn ensure_delegate_open_handlers() {
        if DELEGATE_OPEN_HOOKED.load(Ordering::Acquire) {
            return;
        }
        let Some(app_cls) = AnyClass::get(c"NSApplication") else {
            return;
        };
        unsafe {
            let ns_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
            if ns_app.is_null() {
                return;
            }
            let delegate: *mut AnyObject = msg_send![ns_app, delegate];
            if delegate.is_null() {
                return;
            }
            let delegate_cls = objc2::ffi::object_getClass(delegate) as *mut AnyClass;
            if delegate_cls.is_null() {
                return;
            }

            let open_urls_imp: Imp = std::mem::transmute::<
                extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
                Imp,
            >(handle_open_urls);
            let open_files_imp: Imp = std::mem::transmute::<
                extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
                Imp,
            >(handle_open_files);
            let open_file_imp: Imp = std::mem::transmute::<
                extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool,
                Imp,
            >(handle_open_file);

            let _ = objc2::ffi::class_addMethod(
                delegate_cls,
                sel!(application:openURLs:),
                open_urls_imp,
                c"v@:@@".as_ptr(),
            );
            let _ = objc2::ffi::class_addMethod(
                delegate_cls,
                sel!(application:openFiles:),
                open_files_imp,
                c"v@:@@".as_ptr(),
            );
            let _ = objc2::ffi::class_addMethod(
                delegate_cls,
                sel!(application:openFile:),
                open_file_imp,
                c"B@:@@".as_ptr(),
            );

            // Re-assign the same delegate so NSApplication refreshes its cached
            // `respondsToSelector:` bitmask for `application:openURLs:`.
            let _: *mut AnyObject = msg_send![delegate, retain];
            let _: () = msg_send![ns_app, setDelegate: std::ptr::null_mut::<AnyObject>()];
            let _: () = msg_send![ns_app, setDelegate: delegate];
            let _: () = msg_send![delegate, release];

            DELEGATE_OPEN_HOOKED.store(true, Ordering::Release);
        }
    }

    extern "C" fn handle_menu_item(_this: *mut AnyObject, _cmd: Sel, sender: *mut AnyObject) {
        if sender.is_null() {
            return;
        }
        // SAFETY: `sender` is the `NSMenuItem` invoking this action on the main thread.
        let tag: isize = unsafe { msg_send![sender, tag] };
        let Some(command) = MenuCommand::from_tag(tag) else {
            return;
        };
        if let Ok(guard) = COMMAND_SINK.lock()
            && let Some(sink) = guard.as_ref()
        {
            sink(command);
        }
    }

    unsafe fn menu_target() -> *mut AnyObject {
        MENU_TARGET
            .get_or_init(|| unsafe {
                let cls = if let Some(existing) = AnyClass::get(c"FolioFlowMenuTarget") {
                    existing
                } else {
                    let super_cls = AnyClass::get(c"NSObject").expect("NSObject class");
                    let mut builder = ClassBuilder::new(c"FolioFlowMenuTarget", super_cls)
                        .expect("FolioFlowMenuTarget class builder");
                    let imp: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) = handle_menu_item;
                    builder.add_method(sel!(handleMenuItem:), imp);
                    builder.register()
                };
                let obj: *mut AnyObject = msg_send![cls, new];
                TargetPtr(obj)
            })
            .0
    }

    unsafe fn ns_string(value: &str) -> *mut AnyObject {
        let Ok(cstr) = CString::new(value) else {
            return std::ptr::null_mut();
        };
        let Some(string_cls) = AnyClass::get(c"NSString") else {
            return std::ptr::null_mut();
        };
        let ptr: *const c_char = cstr.as_ptr();
        unsafe { msg_send![string_cls, stringWithUTF8String: ptr] }
    }

    unsafe fn new_menu(title: &str, autoenables: bool) -> *mut AnyObject {
        let Some(menu_cls) = AnyClass::get(c"NSMenu") else {
            return std::ptr::null_mut();
        };
        unsafe {
            let title_ns = ns_string(title);
            let alloc: *mut AnyObject = msg_send![menu_cls, alloc];
            let menu: *mut AnyObject = msg_send![alloc, initWithTitle: title_ns];
            if !menu.is_null() {
                let _: () = msg_send![menu, setAutoenablesItems: Bool::new(autoenables)];
            }
            menu
        }
    }

    unsafe fn add_separator(menu: *mut AnyObject) {
        let Some(item_cls) = AnyClass::get(c"NSMenuItem") else {
            return;
        };
        unsafe {
            let sep: *mut AnyObject = msg_send![item_cls, separatorItem];
            if !sep.is_null() {
                let _: () = msg_send![menu, addItem: sep];
            }
        }
    }

    unsafe fn add_command_item(
        menu: *mut AnyObject,
        target: *mut AnyObject,
        title: &str,
        key: &str,
        modifiers: usize,
        command: MenuCommand,
    ) {
        let Some(item_cls) = AnyClass::get(c"NSMenuItem") else {
            return;
        };
        unsafe {
            let title_ns = ns_string(title);
            let key_ns = ns_string(key);
            let alloc: *mut AnyObject = msg_send![item_cls, alloc];
            let item: *mut AnyObject = msg_send![
                alloc,
                initWithTitle: title_ns,
                action: sel!(handleMenuItem:),
                keyEquivalent: key_ns
            ];
            if !item.is_null() {
                let _: () = msg_send![item, setTarget: target];
                let _: () = msg_send![item, setTag: command.to_tag()];
                if !key.is_empty() {
                    let _: () = msg_send![item, setKeyEquivalentModifierMask: modifiers];
                }
                let _: () = msg_send![menu, addItem: item];
                let _: () = msg_send![item, release];
            }
        }
    }

    unsafe fn add_selector_item(
        menu: *mut AnyObject,
        target: *mut AnyObject,
        title: &str,
        action: Sel,
        key: &str,
        modifiers: usize,
    ) {
        let Some(item_cls) = AnyClass::get(c"NSMenuItem") else {
            return;
        };
        unsafe {
            let title_ns = ns_string(title);
            let key_ns = ns_string(key);
            let alloc: *mut AnyObject = msg_send![item_cls, alloc];
            let item: *mut AnyObject = msg_send![
                alloc,
                initWithTitle: title_ns,
                action: action,
                keyEquivalent: key_ns
            ];
            if !item.is_null() {
                if !target.is_null() {
                    let _: () = msg_send![item, setTarget: target];
                }
                if !key.is_empty() {
                    let _: () = msg_send![item, setKeyEquivalentModifierMask: modifiers];
                }
                let _: () = msg_send![menu, addItem: item];
                let _: () = msg_send![item, release];
            }
        }
    }

    unsafe fn attach_submenu(main_menu: *mut AnyObject, title: &str, submenu: *mut AnyObject) {
        unsafe { attach_tagged_submenu(main_menu, title, submenu, 0) };
    }

    unsafe fn attach_tagged_submenu(
        parent_menu: *mut AnyObject,
        title: &str,
        submenu: *mut AnyObject,
        tag: isize,
    ) {
        let Some(item_cls) = AnyClass::get(c"NSMenuItem") else {
            return;
        };
        unsafe {
            let title_ns = ns_string(title);
            let empty_ns = ns_string("");
            let alloc: *mut AnyObject = msg_send![item_cls, alloc];
            let item: *mut AnyObject = msg_send![
                alloc,
                initWithTitle: title_ns,
                action: Option::<Sel>::None,
                keyEquivalent: empty_ns
            ];
            if !item.is_null() {
                if tag != 0 {
                    let _: () = msg_send![item, setTag: tag];
                }
                let _: () = msg_send![item, setSubmenu: submenu];
                let _: () = msg_send![parent_menu, addItem: item];
                let _: () = msg_send![item, release];
            }
        }
    }

    unsafe fn add_disabled_item(menu: *mut AnyObject, title: &str) {
        let Some(item_cls) = AnyClass::get(c"NSMenuItem") else {
            return;
        };
        unsafe {
            let title_ns = ns_string(title);
            let empty_ns = ns_string("");
            let alloc: *mut AnyObject = msg_send![item_cls, alloc];
            let item: *mut AnyObject = msg_send![
                alloc,
                initWithTitle: title_ns,
                action: Option::<Sel>::None,
                keyEquivalent: empty_ns
            ];
            if !item.is_null() {
                let _: () = msg_send![item, setEnabled: Bool::NO];
                let _: () = msg_send![menu, addItem: item];
                let _: () = msg_send![item, release];
            }
        }
    }

    unsafe fn find_submenu_by_tag(
        menu: *mut AnyObject,
        target_tag: isize,
    ) -> Option<*mut AnyObject> {
        if menu.is_null() {
            return None;
        }
        unsafe {
            let count: isize = msg_send![menu, numberOfItems];
            for index in 0..count {
                let item: *mut AnyObject = msg_send![menu, itemAtIndex: index];
                if item.is_null() {
                    continue;
                }
                let submenu: *mut AnyObject = msg_send![item, submenu];
                if submenu.is_null() {
                    continue;
                }
                let tag: isize = msg_send![item, tag];
                if tag == target_tag {
                    return Some(submenu);
                }
                if let Some(found) = find_submenu_by_tag(submenu, target_tag) {
                    return Some(found);
                }
            }
        }
        None
    }

    unsafe fn populate_recent_menu(
        menu: *mut AnyObject,
        target: *mut AnyObject,
        language: Language,
        recent_files: &[PathBuf],
    ) {
        if menu.is_null() {
            return;
        }
        let l = labels(language);
        unsafe {
            let _: () = msg_send![menu, removeAllItems];
            if recent_files.is_empty() {
                add_disabled_item(menu, l.no_recent);
                return;
            }
            let display_labels = crate::preferences::recent_display_labels(recent_files);
            for (index, title) in display_labels
                .iter()
                .take(crate::preferences::MAX_RECENT_FILES)
                .enumerate()
            {
                add_command_item(menu, target, title, "", 0, MenuCommand::OpenRecent(index));
            }
            add_separator(menu);
            add_command_item(
                menu,
                target,
                l.clear_recent,
                "",
                0,
                MenuCommand::ClearRecent,
            );
        }
    }

    unsafe fn build_main_menu(ns_app: *mut AnyObject, language: Language) {
        let l = labels(language);
        unsafe {
            let target = menu_target();
            let main_menu = new_menu("MainMenu", false);
            if main_menu.is_null() {
                return;
            }

            // 1. Application menu ("Folio Flow"): About, Settings, Hide, Quit
            let app_menu = new_menu(l.app, false);
            add_command_item(app_menu, target, l.about, "", 0, MenuCommand::About);
            add_separator(app_menu);
            add_command_item(
                app_menu,
                target,
                l.settings,
                ",",
                MOD_COMMAND,
                MenuCommand::Settings,
            );
            add_separator(app_menu);
            add_selector_item(app_menu, ns_app, l.hide, sel!(hide:), "h", MOD_COMMAND);
            add_selector_item(
                app_menu,
                ns_app,
                l.hide_others,
                sel!(hideOtherApplications:),
                "h",
                MOD_COMMAND | MOD_OPTION,
            );
            add_selector_item(
                app_menu,
                ns_app,
                l.show_all,
                sel!(unhideAllApplications:),
                "",
                0,
            );
            add_separator(app_menu);
            add_command_item(
                app_menu,
                target,
                l.quit,
                "q",
                MOD_COMMAND,
                MenuCommand::Quit,
            );
            attach_submenu(main_menu, l.app, app_menu);
            let _: () = msg_send![app_menu, release];

            // 2. File menu
            let file_menu = new_menu(l.file, false);
            add_command_item(
                file_menu,
                target,
                l.new_tab,
                "t",
                MOD_COMMAND,
                MenuCommand::NewTab,
            );
            add_command_item(
                file_menu,
                target,
                l.open,
                "o",
                MOD_COMMAND,
                MenuCommand::Open,
            );
            let recent_menu = new_menu(l.open_recent, false);
            attach_tagged_submenu(file_menu, l.open_recent, recent_menu, RECENT_SUBMENU_TAG);
            let _: () = msg_send![recent_menu, release];
            add_separator(file_menu);
            add_command_item(
                file_menu,
                target,
                l.save,
                "s",
                MOD_COMMAND,
                MenuCommand::Save,
            );
            add_command_item(
                file_menu,
                target,
                l.save_as,
                "s",
                MOD_COMMAND | MOD_SHIFT,
                MenuCommand::SaveAs,
            );
            add_command_item(
                file_menu,
                target,
                l.close_tab,
                "w",
                MOD_COMMAND,
                MenuCommand::CloseTab,
            );
            add_separator(file_menu);
            add_command_item(
                file_menu,
                target,
                l.export,
                "e",
                MOD_COMMAND,
                MenuCommand::Export,
            );
            add_command_item(
                file_menu,
                target,
                l.merge_documents,
                "",
                0,
                MenuCommand::MergeDocuments,
            );
            add_command_item(file_menu, target, l.compact, "", 0, MenuCommand::Compact);
            add_separator(file_menu);
            add_command_item(
                file_menu,
                target,
                l.print,
                "p",
                MOD_COMMAND,
                MenuCommand::Print,
            );
            attach_submenu(main_menu, l.file, file_menu);
            let _: () = msg_send![file_menu, release];

            // 3. Edit menu
            let edit_menu = new_menu(l.edit, false);
            add_command_item(
                edit_menu,
                target,
                l.undo,
                "z",
                MOD_COMMAND,
                MenuCommand::Undo,
            );
            add_command_item(
                edit_menu,
                target,
                l.redo,
                "z",
                MOD_COMMAND | MOD_SHIFT,
                MenuCommand::Redo,
            );
            add_separator(edit_menu);
            add_command_item(
                edit_menu,
                target,
                l.find,
                "f",
                MOD_COMMAND,
                MenuCommand::Find,
            );
            add_command_item(
                edit_menu,
                target,
                l.find_next,
                "g",
                MOD_COMMAND,
                MenuCommand::FindNext,
            );
            add_command_item(
                edit_menu,
                target,
                l.find_prev,
                "g",
                MOD_COMMAND | MOD_SHIFT,
                MenuCommand::FindPrev,
            );
            add_separator(edit_menu);
            add_command_item(
                edit_menu,
                target,
                l.rotate_left,
                "r",
                MOD_COMMAND | MOD_SHIFT,
                MenuCommand::RotateLeft,
            );
            add_command_item(
                edit_menu,
                target,
                l.rotate_right,
                "r",
                MOD_COMMAND,
                MenuCommand::RotateRight,
            );
            add_command_item(edit_menu, target, l.extract, "", 0, MenuCommand::Extract);
            add_command_item(
                edit_menu,
                target,
                l.delete_pages,
                "",
                0,
                MenuCommand::DeletePages,
            );
            attach_submenu(main_menu, l.edit, edit_menu);
            let _: () = msg_send![edit_menu, release];

            // 4. View menu
            let view_menu = new_menu(l.view, false);
            add_command_item(
                view_menu,
                target,
                l.sidebar,
                "b",
                MOD_COMMAND,
                MenuCommand::ToggleSidebar,
            );
            add_separator(view_menu);
            add_command_item(
                view_menu,
                target,
                l.single_page,
                "",
                0,
                MenuCommand::SinglePage,
            );
            add_command_item(
                view_menu,
                target,
                l.double_page,
                "",
                0,
                MenuCommand::DoublePage,
            );
            add_command_item(
                view_menu,
                target,
                l.organizer,
                "",
                0,
                MenuCommand::Organizer,
            );
            add_separator(view_menu);
            add_command_item(
                view_menu,
                target,
                l.zoom_in,
                "=",
                MOD_COMMAND,
                MenuCommand::ZoomIn,
            );
            add_command_item(
                view_menu,
                target,
                l.zoom_out,
                "-",
                MOD_COMMAND,
                MenuCommand::ZoomOut,
            );
            add_command_item(
                view_menu,
                target,
                l.actual_size,
                "0",
                MOD_COMMAND,
                MenuCommand::ZoomReset,
            );
            // Leave Cmd+digits available for tab selection.
            add_command_item(view_menu, target, l.fit_width, "", 0, MenuCommand::FitWidth);
            add_command_item(view_menu, target, l.fit_page, "", 0, MenuCommand::FitPage);
            add_separator(view_menu);
            add_command_item(
                view_menu,
                target,
                l.back,
                "[",
                MOD_COMMAND,
                MenuCommand::NavigateBack,
            );
            add_command_item(
                view_menu,
                target,
                l.forward,
                "]",
                MOD_COMMAND,
                MenuCommand::NavigateForward,
            );
            add_separator(view_menu);
            add_command_item(
                view_menu,
                target,
                l.immersive,
                "",
                0,
                MenuCommand::ToggleImmersive,
            );
            add_command_item(
                view_menu,
                target,
                l.presentation,
                "",
                0,
                MenuCommand::StartPresentation,
            );
            attach_submenu(main_menu, l.view, view_menu);
            let _: () = msg_send![view_menu, release];

            // 5. Window menu (autoenablesItems = true so AppKit manages native window actions)
            let window_menu = new_menu(l.window, true);
            add_selector_item(
                window_menu,
                std::ptr::null_mut(),
                l.minimize,
                sel!(performMiniaturize:),
                "m",
                MOD_COMMAND,
            );
            add_selector_item(
                window_menu,
                std::ptr::null_mut(),
                l.zoom_window,
                sel!(performZoom:),
                "",
                0,
            );
            add_selector_item(
                window_menu,
                std::ptr::null_mut(),
                l.full_screen,
                sel!(toggleFullScreen:),
                "f",
                MOD_COMMAND | MOD_CONTROL,
            );
            add_separator(window_menu);
            add_command_item(
                window_menu,
                target,
                l.merge_all_windows,
                "",
                0,
                MenuCommand::MergeAllWindows,
            );
            add_separator(window_menu);
            add_selector_item(
                window_menu,
                ns_app,
                l.bring_all_to_front,
                sel!(arrangeInFront:),
                "",
                0,
            );
            attach_submenu(main_menu, l.window, window_menu);
            let _: () = msg_send![ns_app, setMainMenu: main_menu];
            let _: () = msg_send![ns_app, setWindowsMenu: window_menu];
            let _: () = msg_send![window_menu, release];
            let _: () = msg_send![main_menu, release];
        }
    }

    unsafe fn update_menu_items(menu: *mut AnyObject, state: &MenuState) {
        if menu.is_null() {
            return;
        }
        unsafe {
            let count: isize = msg_send![menu, numberOfItems];
            for index in 0..count {
                let item: *mut AnyObject = msg_send![menu, itemAtIndex: index];
                if item.is_null() {
                    continue;
                }
                let tag: isize = msg_send![item, tag];
                if let Some(cmd) = MenuCommand::from_tag(tag) {
                    let _: () = msg_send![item, setEnabled: Bool::new(item_enabled(cmd, state))];
                    let check: isize = if item_checked(cmd, state) { 1 } else { 0 };
                    let _: () = msg_send![item, setState: check];
                }
                let submenu: *mut AnyObject = msg_send![item, submenu];
                if !submenu.is_null() {
                    update_menu_items(submenu, state);
                }
            }
        }
    }

    unsafe fn is_packaged_app_bundle() -> bool {
        let Some(bundle_cls) = AnyClass::get(c"NSBundle") else {
            return false;
        };
        let main_bundle: *mut AnyObject = unsafe { msg_send![bundle_cls, mainBundle] };
        if main_bundle.is_null() {
            return false;
        }
        unsafe {
            let bundle_path: *mut AnyObject = msg_send![main_bundle, bundlePath];
            if !bundle_path.is_null() {
                let suffix = ns_string(".app");
                let is_app: Bool = msg_send![bundle_path, hasSuffix: suffix];
                if is_app.as_bool() {
                    return true;
                }
            }
            for key_name in ["CFBundleIconName", "CFBundleIconFile"] {
                let key = ns_string(key_name);
                let val: *mut AnyObject = msg_send![main_bundle, objectForInfoDictionaryKey: key];
                if !val.is_null() {
                    return true;
                }
            }
        }
        false
    }

    unsafe fn install_app_icon(ns_app: *mut AnyObject) {
        // When launched from a packaged `.app` bundle, never replace the
        // system-managed bundle icon (`Assets.car` / `.icns`) with the bare
        // 64x64 fallback PNG.
        if unsafe { is_packaged_app_bundle() } {
            return;
        }
        const ICON_PNG: &[u8] = include_bytes!("../../assets/icon/folio.png");
        let (Some(data_cls), Some(image_cls)) =
            (AnyClass::get(c"NSData"), AnyClass::get(c"NSImage"))
        else {
            return;
        };
        unsafe {
            let data: *mut AnyObject = msg_send![
                data_cls,
                dataWithBytes: ICON_PNG.as_ptr().cast::<std::ffi::c_void>(),
                length: ICON_PNG.len()
            ];
            if data.is_null() {
                return;
            }
            let alloc: *mut AnyObject = msg_send![image_cls, alloc];
            let image: *mut AnyObject = msg_send![alloc, initWithData: data];
            if !image.is_null() {
                let _: () = msg_send![ns_app, setApplicationIconImage: image];
                let _: () = msg_send![image, release];
            }
        }
    }

    pub fn init_process_name() {
        let Some(cls) = AnyClass::get(c"NSProcessInfo") else {
            return;
        };
        unsafe {
            let info: *mut AnyObject = msg_send![cls, processInfo];
            if !info.is_null() {
                let name = ns_string("Folio Flow");
                if !name.is_null() {
                    let _: () = msg_send![info, setProcessName: name];
                }
            }
        }
    }

    pub fn sync(state: MenuState) {
        let Some(app_cls) = AnyClass::get(c"NSApplication") else {
            return;
        };
        // SAFETY: invoked on the AppKit main thread via `window::run`.
        unsafe {
            let ns_app: *mut AnyObject = msg_send![app_cls, sharedApplication];
            if ns_app.is_null() {
                return;
            }
            let (first_install, needs_rebuild) = INSTALLED_LANGUAGE
                .lock()
                .map(|guard| (guard.is_none(), *guard != Some(state.language)))
                .unwrap_or((true, true));
            if first_install {
                init_process_name();
                ensure_delegate_open_handlers();
                install_app_icon(ns_app);
            }
            if needs_rebuild {
                build_main_menu(ns_app, state.language);
                if let Ok(mut guard) = INSTALLED_LANGUAGE.lock() {
                    *guard = Some(state.language);
                }
            }
            let recent_changed = INSTALLED_RECENT
                .lock()
                .map(|guard| guard.as_deref() != Some(state.recent_files.as_slice()))
                .unwrap_or(true);
            let main_menu: *mut AnyObject = msg_send![ns_app, mainMenu];
            if (needs_rebuild || recent_changed)
                && let Some(recent_menu) = find_submenu_by_tag(main_menu, RECENT_SUBMENU_TAG)
            {
                populate_recent_menu(
                    recent_menu,
                    menu_target(),
                    state.language,
                    &state.recent_files,
                );
                if let Ok(mut guard) = INSTALLED_RECENT.lock() {
                    *guard = Some(state.recent_files.clone());
                }
            }
            update_menu_items(main_menu, &state);
        }
    }
}

#[cfg(target_os = "macos")]
pub fn init_process_name() {
    platform::init_process_name();
}

#[cfg(not(target_os = "macos"))]
pub fn init_process_name() {}

#[cfg(target_os = "macos")]
pub fn install_sink(sink: Box<dyn Fn(MenuCommand) + Send + Sync>) {
    platform::install_sink(sink);
}

#[cfg(not(target_os = "macos"))]
pub fn install_sink(_sink: Box<dyn Fn(MenuCommand) + Send + Sync>) {}

#[cfg(target_os = "macos")]
pub fn install_open_file_handler(sink: Box<dyn Fn(std::path::PathBuf) + Send + Sync>) {
    platform::install_open_file_handler(sink);
}

#[cfg(not(target_os = "macos"))]
pub fn install_open_file_handler(_sink: Box<dyn Fn(std::path::PathBuf) + Send + Sync>) {}

#[cfg(target_os = "macos")]
pub fn sync(state: MenuState) {
    platform::sync(state);
}

#[cfg(not(target_os = "macos"))]
pub fn sync(_state: MenuState) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state() -> MenuState {
        MenuState {
            language: Language::Zh,
            can_close_tab: true,
            has_document: true,
            busy: false,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_extract: true,
            can_delete: true,
            can_find_step: false,
            sidebar_open: true,
            view_mode: ViewMode::Reader,
            double_page: false,
            can_back: false,
            can_forward: false,
            immersive: false,
            presenting: false,
            dialog_open: false,
            can_merge_windows: false,
            can_merge_documents: false,
            recent_files: vec![PathBuf::from("/tmp/sample.pdf")],
        }
    }

    #[test]
    fn bilingual_menu_labels_cover_all_top_level_menus_and_app_items() {
        let zh = labels(Language::Zh);
        let en = labels(Language::En);

        assert_eq!(zh.app, "Folio Flow");
        assert_eq!(en.app, "Folio Flow");
        assert_eq!(zh.file, "文件");
        assert_eq!(en.file, "File");
        assert_eq!(zh.open_recent, "最近打开");
        assert_eq!(en.open_recent, "Open Recent");
        assert_eq!(zh.edit, "编辑");
        assert_eq!(en.edit, "Edit");
        assert_eq!(zh.view, "视图");
        assert_eq!(en.view, "View");
        assert_eq!(zh.window, "窗口");
        assert_eq!(en.window, "Window");
        assert!(zh.about.contains("Folio Flow"));
        assert!(en.about.contains("Folio Flow"));
        assert!(zh.quit.contains("Folio Flow"));
        assert!(en.quit.contains("Folio Flow"));
        assert_ne!(zh.settings, en.settings);
        assert_ne!(zh.close_tab, en.close_tab);
    }

    #[test]
    fn menu_enable_and_check_states_follow_document_and_view_state() {
        let mut state = sample_state();
        assert!(item_enabled(MenuCommand::Open, &state));
        assert!(item_enabled(MenuCommand::OpenRecent(0), &state));
        assert!(!item_enabled(MenuCommand::OpenRecent(1), &state));
        assert!(item_enabled(MenuCommand::ClearRecent, &state));
        assert!(!item_enabled(MenuCommand::Save, &state));
        assert!(item_enabled(MenuCommand::SaveAs, &state));
        assert!(item_checked(MenuCommand::ToggleSidebar, &state));
        assert!(item_checked(MenuCommand::SinglePage, &state));
        assert!(!item_checked(MenuCommand::DoublePage, &state));

        state.dirty = true;
        state.can_undo = true;
        state.double_page = true;
        assert!(item_enabled(MenuCommand::Save, &state));
        assert!(item_enabled(MenuCommand::Undo, &state));
        assert!(item_checked(MenuCommand::DoublePage, &state));
        assert!(!item_checked(MenuCommand::SinglePage, &state));

        state.has_document = false;
        state.recent_files.clear();
        assert!(!item_enabled(MenuCommand::OpenRecent(0), &state));
        assert!(!item_enabled(MenuCommand::ClearRecent, &state));
        assert!(!item_enabled(MenuCommand::SaveAs, &state));
        assert!(item_enabled(MenuCommand::CloseTab, &state));
        state.can_close_tab = false;
        assert!(!item_enabled(MenuCommand::CloseTab, &state));
        assert!(item_enabled(MenuCommand::Settings, &state));
        assert!(item_enabled(MenuCommand::Quit, &state));
    }

    #[test]
    fn all_menu_command_tags_round_trip() {
        let all = [
            MenuCommand::About,
            MenuCommand::Settings,
            MenuCommand::Quit,
            MenuCommand::NewTab,
            MenuCommand::Open,
            MenuCommand::ClearRecent,
            MenuCommand::Save,
            MenuCommand::SaveAs,
            MenuCommand::CloseTab,
            MenuCommand::Export,
            MenuCommand::Compact,
            MenuCommand::MergeDocuments,
            MenuCommand::Print,
            MenuCommand::Undo,
            MenuCommand::Redo,
            MenuCommand::Find,
            MenuCommand::FindNext,
            MenuCommand::FindPrev,
            MenuCommand::RotateLeft,
            MenuCommand::RotateRight,
            MenuCommand::Extract,
            MenuCommand::DeletePages,
            MenuCommand::ToggleSidebar,
            MenuCommand::SinglePage,
            MenuCommand::DoublePage,
            MenuCommand::Organizer,
            MenuCommand::ZoomIn,
            MenuCommand::ZoomOut,
            MenuCommand::ZoomReset,
            MenuCommand::FitWidth,
            MenuCommand::FitPage,
            MenuCommand::NavigateBack,
            MenuCommand::NavigateForward,
            MenuCommand::ToggleImmersive,
            MenuCommand::StartPresentation,
            MenuCommand::MergeAllWindows,
        ];
        for cmd in all {
            assert_eq!(MenuCommand::from_tag(cmd.to_tag()), Some(cmd));
        }
        for index in 0..MAX_RECENT_FILES {
            let cmd = MenuCommand::OpenRecent(index);
            assert_eq!(MenuCommand::from_tag(cmd.to_tag()), Some(cmd));
        }
        assert_eq!(
            MenuCommand::from_tag(RECENT_TAG_BASE + MAX_RECENT_FILES as isize),
            None
        );
    }

    #[test]
    fn merge_all_windows_enabled_state_and_bilingual_labels() {
        let mut state = sample_state();
        assert!(!item_enabled(MenuCommand::MergeAllWindows, &state));
        state.can_merge_windows = true;
        assert!(item_enabled(MenuCommand::MergeAllWindows, &state));
        state.busy = true;
        assert!(!item_enabled(MenuCommand::MergeAllWindows, &state));

        assert_eq!(labels(Language::Zh).merge_all_windows, "合并所有窗口");
        assert_eq!(labels(Language::En).merge_all_windows, "Merge All Windows");
    }
}
