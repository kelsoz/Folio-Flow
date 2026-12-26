//! Cross-window open-document registry and activation handoff.
//!
//! Each running window advertises the canonical keys of all documents it holds
//! (currently 0 or 1; future multi-tab windows simply list every open tab) in a
//! per-process JSON file. When a new process is launched for a PDF that is
//! already open in a live window, it hands focus over via `WM_COPYDATA` carrying
//! the target document key and exits without creating a duplicate window.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
/// Sentinel `hwnd` written by a leader process during early startup (before
/// Iced creates its native `HWND`) so concurrent Explorer launches hand off
/// their files into tabs instead of spawning duplicate windows.
#[cfg(not(test))]
const PENDING_WINDOW_HANDLE: isize = -1;
/// Identifies Folio Flow document-activation `WM_COPYDATA` payloads.
#[cfg(windows)]
pub const ACTIVATE_DOCUMENT_MAGIC: usize = 0x464F_4C31;
/// Asks a live window to restore itself and take the foreground. Sent by a
/// process the user just launched, which is allowed to grant that right.
#[cfg(windows)]
pub const RAISE_WINDOW_MAGIC: usize = 0x464F_4C32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowRecord {
    pub version: u32,
    pub pid: u32,
    pub hwnd: isize,
    /// Normalized canonical keys of documents open (or currently opening) in
    /// this window. Forward-compatible with multi-tab windows.
    pub documents: Vec<String>,
    /// Original file paths of documents open in this window (used by
    /// "Merge All Windows" to reopen peer tabs in the target window).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Whether this window currently holds OS foreground focus.
    #[serde(default)]
    pub focused: bool,
    /// Unix epoch timestamp in milliseconds when this window was last focused
    /// (or registered), used as an O(N) MRU tie-breaker when all windows are in
    /// the background.
    #[serde(default)]
    pub last_focused_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct OpenTabRequest {
    version: u32,
    paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivationCommand {
    pub version: u32,
    /// Normalized canonical key of the document to focus.
    pub document: String,
    /// Original path requested by the launching process.
    pub path: String,
}

type ActivationSink = Box<dyn Fn(ActivationCommand) + Send + Sync>;
type InboxSink = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct LocalWindow {
    hwnd: isize,
    documents: Vec<String>,
    paths: Vec<String>,
    focused: bool,
    last_focused_ms: u64,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

static LOCAL: LazyLock<Mutex<LocalWindow>> = LazyLock::new(Default::default);
static ACTIVATION_SINK: LazyLock<Mutex<Option<ActivationSink>>> = LazyLock::new(Default::default);
static INBOX_SINK: LazyLock<Mutex<Option<InboxSink>>> = LazyLock::new(Default::default);
static INBOX_LISTENER_STARTED: AtomicBool = AtomicBool::new(false);

/// Produces a stable comparison key for a document path across relative paths,
/// symlinks, slash styles, verbatim `\\?\` prefixes, and Windows case folding.
pub fn normalize_document_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| absolutize_lexically(path));
    normalize_path_string(&resolved.to_string_lossy())
}

fn absolutize_lexically(path: &Path) -> PathBuf {
    let base = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };

    let mut clean = PathBuf::new();
    for component in base.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    clean
}

fn normalize_path_string(raw: &str) -> String {
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(verbatim) = raw.strip_prefix(r"\\?\") {
        verbatim.to_owned()
    } else {
        raw.to_owned()
    };

    #[cfg(windows)]
    {
        stripped.replace('/', r"\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped
    }
}

fn instances_dir() -> Option<PathBuf> {
    crate::preferences::directory().map(|dir| dir.join("instances"))
}

fn record_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("window-{pid}.json"))
}

fn merge_close_signal_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("merge-close-{pid}.signal"))
}

fn write_record(dir: &Path, record: &WindowRecord) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let target = record_path(dir, record.pid);
    let tmp = dir.join(format!("window-{}.json.tmp", record.pid));
    let bytes = serde_json::to_vec(record)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    fs::write(&tmp, bytes)?;
    // On Windows `fs::rename` fails if the destination already exists.
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    if let Err(error) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

fn sync_local_record(state: &LocalWindow) {
    if cfg!(test) {
        return;
    }
    let Some(dir) = instances_dir() else {
        return;
    };
    let pid = std::process::id();
    if state.hwnd == 0 {
        let _ = fs::remove_file(record_path(&dir, pid));
        return;
    }
    let record = WindowRecord {
        version: PROTOCOL_VERSION,
        pid,
        hwnd: state.hwnd,
        documents: state.documents.clone(),
        paths: state.paths.clone(),
        focused: state.focused,
        last_focused_ms: state.last_focused_ms,
    };
    if let Err(error) = write_record(&dir, &record) {
        log::warn!("could not update window registry: {error}");
    }
}

pub fn install_activation_sink(sink: ActivationSink) {
    if let Ok(mut guard) = ACTIVATION_SINK.lock() {
        *guard = Some(sink);
    }
}

/// Wakes this process when another process drops an open-tab or merge-close file.
///
/// The files stay the record of what to do. This listener replaces the idle
/// poll: the sender signals once, and the app drains the directory then.
pub fn install_inbox_listener(sink: InboxSink) {
    if let Ok(mut guard) = INBOX_SINK.lock() {
        *guard = Some(sink);
    }
    ensure_inbox_endpoint();
    if INBOX_LISTENER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    spawn_inbox_listener();
}

fn signal_inbox() {
    if let Ok(guard) = INBOX_SINK.lock()
        && let Some(sink) = guard.as_ref()
    {
        sink();
    }
}

fn notify_inbox(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    notify_inbox_windows(pid);
    #[cfg(unix)]
    notify_inbox_unix(pid);
}

fn ensure_inbox_endpoint() {
    #[cfg(windows)]
    ensure_inbox_event();
    #[cfg(unix)]
    ensure_inbox_socket();
}

fn spawn_inbox_listener() {
    #[cfg(windows)]
    spawn_inbox_windows();
    #[cfg(unix)]
    spawn_inbox_unix();
}

#[cfg(windows)]
fn inbox_event_name(pid: u32) -> String {
    format!("Local\\FolioFlow-Inbox-{pid}")
}

#[cfg(windows)]
fn wide_name(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Raw event handle. `HANDLE` itself is not `Send`.
#[cfg(windows)]
static INBOX_EVENT: LazyLock<Mutex<Option<isize>>> = LazyLock::new(|| Mutex::new(None));

#[cfg(windows)]
fn ensure_inbox_event() {
    use windows::Win32::System::Threading::CreateEventW;
    use windows::core::PCWSTR;

    let Ok(mut slot) = INBOX_EVENT.lock() else {
        return;
    };
    if slot.is_some() {
        return;
    }
    let wide = wide_name(&inbox_event_name(std::process::id()));
    // SAFETY: `wide` is a null-terminated UTF-16 name living for this call.
    // The returned handle is kept for the process lifetime so the name stays published.
    let created = unsafe { CreateEventW(None, false, false, PCWSTR(wide.as_ptr())) };
    match created {
        Ok(handle) if !handle.0.is_null() => *slot = Some(handle.0 as isize),
        Ok(_) => log::warn!("inbox event was not created"),
        Err(error) => log::warn!("could not create inbox event: {error}"),
    }
}

#[cfg(windows)]
fn spawn_inbox_windows() {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::WaitForSingleObject;

    let Ok(slot) = INBOX_EVENT.lock() else {
        return;
    };
    let Some(raw) = *slot else {
        return;
    };
    drop(slot);
    let _ = std::thread::Builder::new()
        .name("folio-inbox".into())
        .spawn(move || {
            let handle = HANDLE(raw as *mut c_void);
            loop {
                // SAFETY: `handle` is the process-lifetime inbox event.
                let wait = unsafe { WaitForSingleObject(handle, u32::MAX) };
                if wait != WAIT_OBJECT_0 {
                    log::warn!("inbox wait ended ({wait:?})");
                    break;
                }
                signal_inbox();
            }
        });
}

#[cfg(windows)]
fn notify_inbox_windows(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows::core::PCWSTR;

    let wide = wide_name(&inbox_event_name(pid));
    // SAFETY: `wide` is null-terminated and outlives `OpenEventW`. The opened
    // handle is closed before this function returns.
    unsafe {
        let Ok(handle) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) else {
            return;
        };
        let _ = SetEvent(handle);
        let _ = CloseHandle(handle);
    }
}

#[cfg(unix)]
fn inbox_socket_path(pid: u32) -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(std::env::temp_dir().join(format!("folio-inbox-{pid}.sock")))
    }
    #[cfg(not(test))]
    {
        instances_dir().map(|dir| dir.join(format!("inbox-{pid}.sock")))
    }
}

#[cfg(unix)]
static INBOX_SOCKET: LazyLock<Mutex<Option<std::os::unix::net::UnixListener>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(unix)]
fn ensure_inbox_socket() {
    use std::os::unix::net::UnixListener;

    let Ok(mut slot) = INBOX_SOCKET.lock() else {
        return;
    };
    if slot.is_some() {
        return;
    }
    let Some(path) = inbox_socket_path(std::process::id()) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(listener) => *slot = Some(listener),
        Err(error) => log::warn!("could not bind inbox socket: {error}"),
    }
}

#[cfg(unix)]
fn spawn_inbox_unix() {
    let Ok(mut slot) = INBOX_SOCKET.lock() else {
        return;
    };
    let Some(listener) = slot.take() else {
        return;
    };
    drop(slot);
    let _ = std::thread::Builder::new()
        .name("folio-inbox".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if stream.is_ok() {
                    signal_inbox();
                }
            }
        });
}

#[cfg(unix)]
fn notify_inbox_unix(pid: u32) {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let Some(path) = inbox_socket_path(pid) else {
        return;
    };
    if let Ok(mut stream) = UnixStream::connect(path) {
        let _ = stream.write_all(&[1]);
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn set_window_handle(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    if let Ok(mut state) = LOCAL.lock()
        && state.hwnd != hwnd
    {
        state.hwnd = hwnd;
        if state.last_focused_ms == 0 {
            state.focused = true;
            state.last_focused_ms = now_epoch_ms();
        }
        sync_local_record(&state);
    }
}

/// Registers the current process in the cross-window registry on non-Windows
/// platforms (Windows registers via `set_window_handle` once its HWND is ready).
pub fn register_current_window() {
    #[cfg(not(windows))]
    {
        let pid = std::process::id() as isize;
        if let Ok(mut state) = LOCAL.lock()
            && state.hwnd != pid
        {
            state.hwnd = pid;
            if state.last_focused_ms == 0 {
                state.focused = true;
                state.last_focused_ms = now_epoch_ms();
            }
            sync_local_record(&state);
        }
    }
}

/// Records whether this window currently holds OS foreground focus, updating
/// its MRU focus timestamp when gaining focus.
pub fn set_window_focused(focused: bool) {
    if let Ok(mut state) = LOCAL.lock() {
        let changed = state.focused != focused || focused;
        state.focused = focused;
        if focused {
            state.last_focused_ms = now_epoch_ms();
        }
        if changed && state.hwnd != 0 {
            sync_local_record(&state);
        }
    }
}

/// Updates the list of documents currently owned by this window (open and/or
/// opening). Multi-tab windows simply pass all tab paths here.
pub fn set_open_documents<'a>(paths: impl IntoIterator<Item = &'a Path>) {
    let mut keys = Vec::new();
    let mut raw_paths = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        let key = normalize_document_key(path);
        if !keys.contains(&key) {
            keys.push(key);
            raw_paths.push(path.to_string_lossy().into_owned());
        }
    }
    if let Ok(mut state) = LOCAL.lock()
        && (state.documents != keys || state.paths != raw_paths)
    {
        state.documents = keys;
        state.paths = raw_paths;
        sync_local_record(&state);
    }
}

pub fn unregister_current_window() {
    if let Ok(mut state) = LOCAL.lock() {
        state.hwnd = 0;
        state.documents.clear();
        state.paths.clear();
        sync_local_record(&state);
    }
    if !cfg!(test)
        && let Some(dir) = instances_dir()
    {
        let _ = fs::remove_file(merge_close_signal_path(&dir, std::process::id()));
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn has_open_document(document_key: &str) -> bool {
    LOCAL
        .lock()
        .is_ok_and(|state| state.documents.iter().any(|doc| doc == document_key))
}

/// Validates an incoming activation payload against this window's live open
/// documents and forwards it to the application loop if owned.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn accept_activation(payload: &[u8]) -> bool {
    let Ok(command) = serde_json::from_slice::<ActivationCommand>(payload) else {
        return false;
    };
    if command.version != PROTOCOL_VERSION || command.document.is_empty() {
        return false;
    }
    if !has_open_document(&command.document) {
        return false;
    }
    if let Ok(guard) = ACTIVATION_SINK.lock()
        && let Some(sink) = guard.as_ref()
    {
        sink(command);
    }
    true
}

/// Checks whether another live Folio Flow window already has `path` open. If
/// so, asks that window to restore/focus itself (and in future multi-tab
/// builds, switch to the matching tab) and returns `true`.
pub fn try_activate_existing_document(path: &Path) -> bool {
    #[cfg(all(windows, not(test)))]
    {
        let Some(dir) = instances_dir() else {
            return false;
        };
        let key = normalize_document_key(path);
        let command = ActivationCommand {
            version: PROTOCOL_VERSION,
            document: key.clone(),
            path: path.to_string_lossy().into_owned(),
        };
        let Ok(payload) = serde_json::to_vec(&command) else {
            return false;
        };
        find_and_activate_in(
            &dir,
            std::process::id(),
            &key,
            is_live_windows_hwnd,
            |record| send_activate_windows(record, &payload),
        )
    }

    #[cfg(not(all(windows, not(test))))]
    {
        let _ = path;
        false
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn find_and_activate_in(
    dir: &Path,
    self_pid: u32,
    document_key: &str,
    mut is_live: impl FnMut(isize, u32) -> bool,
    mut activate: impl FnMut(&WindowRecord) -> bool,
) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };

    let mut activated_any = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("window-") || !name.ends_with(".json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_slice::<WindowRecord>(&bytes) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if record.pid == self_pid {
            continue;
        }
        if record.version != PROTOCOL_VERSION || !is_live(record.hwnd, record.pid) {
            let _ = fs::remove_file(&path);
            continue;
        }
        if !activated_any
            && record.documents.iter().any(|doc| doc == document_key)
            && activate(&record)
        {
            activated_any = true;
        }
    }

    activated_any
}

#[cfg(all(unix, not(test)))]
fn is_live_peer(hwnd: isize, pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let _ = hwnd;
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` only checks process existence without sending a signal.
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(all(windows, not(test)))]
fn is_live_peer(hwnd: isize, pid: u32) -> bool {
    is_live_windows_hwnd(hwnd, pid)
}

#[cfg(not(test))]
fn scan_other_live_windows(dir: &Path, self_pid: u32) -> Vec<WindowRecord> {
    scan_other_live_windows_in(dir, self_pid, is_live_peer)
}

fn scan_other_live_windows_in(
    dir: &Path,
    self_pid: u32,
    mut is_live: impl FnMut(isize, u32) -> bool,
) -> Vec<WindowRecord> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut live = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("window-") || !name.ends_with(".json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_slice::<WindowRecord>(&bytes) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if record.pid == self_pid {
            continue;
        }
        if record.version != PROTOCOL_VERSION || !is_live(record.hwnd, record.pid) {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(merge_close_signal_path(dir, record.pid));
            continue;
        }
        live.push(record);
    }
    live.sort_by_key(|r| r.pid);
    live
}

/// Recognize live windows from older versions that do not hold the portable
/// profile's shared lock. This is a read-only probe, not stale-file cleanup.
#[cfg(all(windows, not(test)))]
pub(crate) fn profile_has_live_windows(profile: &Path) -> bool {
    let Ok(entries) = fs::read_dir(profile.join("instances")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if !name.starts_with("window-") || !name.ends_with(".json") {
            return false;
        }
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<WindowRecord>(&bytes).ok())
            .is_some_and(|r| r.pid != std::process::id() && is_live_peer(r.hwnd, r.pid))
    })
}

/// Returns `true` when at least one other live Folio Flow window is running.
pub fn has_other_live_windows() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        let Some(dir) = instances_dir() else {
            return false;
        };
        !scan_other_live_windows(&dir, std::process::id()).is_empty()
    }
}

/// Collects all document paths from other live Folio Flow windows and signals
/// those peer windows to close gracefully (used by "Merge All Windows").
pub fn collect_other_windows_for_merge() -> Vec<PathBuf> {
    #[cfg(test)]
    {
        Vec::new()
    }
    #[cfg(not(test))]
    {
        let Some(dir) = instances_dir() else {
            return Vec::new();
        };
        collect_merge_in(&dir, std::process::id(), is_live_peer)
    }
}

fn collect_merge_in(
    dir: &Path,
    self_pid: u32,
    is_live: impl FnMut(isize, u32) -> bool,
) -> Vec<PathBuf> {
    let peers = scan_other_live_windows_in(dir, self_pid, is_live);
    let mut merged = Vec::new();
    for peer in peers {
        for raw in peer.paths {
            let p = PathBuf::from(raw);
            if !p.as_os_str().is_empty() {
                merged.push(p);
            }
        }
        let _ = fs::write(merge_close_signal_path(dir, peer.pid), b"merge");
        notify_inbox(peer.pid);
    }
    merged
}

/// Consumes any pending "Merge All Windows" close signal sent to this process.
pub fn take_merge_close_request() -> bool {
    if cfg!(test) {
        return false;
    }
    let Some(dir) = instances_dir() else {
        return false;
    };
    let signal = merge_close_signal_path(&dir, std::process::id());
    if signal.exists() {
        let _ = fs::remove_file(signal);
        true
    } else {
        false
    }
}

/// Picks the best existing window to receive a newly opened tab:
/// 1. Prefer a currently focused (foreground) window.
/// 2. If all windows are in the background, pick the most recently focused
///    window (`last_focused_ms`), which already has warm GPU/PDFium caches and
///    matches standard MRU window behavior with zero extra OS IPC.
fn select_target_window_for_tab(peers: &[WindowRecord]) -> Option<&WindowRecord> {
    peers
        .iter()
        .max_by_key(|peer| (peer.focused, peer.last_focused_ms, peer.pid))
}

fn write_open_tab_request(dir: &Path, target_pid: u32, paths: &[PathBuf]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let raw_paths: Vec<String> = paths
        .iter()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if raw_paths.is_empty() {
        return Ok(());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("open-tab-{target_pid}-{}-{stamp}.json", std::process::id());
    let target = dir.join(&name);
    let tmp = dir.join(format!("{name}.tmp"));
    let payload = serde_json::to_vec(&OpenTabRequest {
        version: PROTOCOL_VERSION,
        paths: raw_paths,
    })
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    fs::write(&tmp, payload)?;
    if let Err(error) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// Coordinates single-instance handoff during process startup.
///
/// Serializes concurrent launches (such as Windows Explorer spawning one
/// process per selected PDF on multi-select → Open) under an OS named mutex so
/// the first process claims leadership with [`PENDING_WINDOW_HANDLE`] and all
/// sibling processes immediately hand off their paths to it as tabs.
///
/// Returns `true` if `paths` were handed off to another live instance and this
/// process should exit immediately.
pub fn coordinate_startup_handoff(paths: &[PathBuf], open_in_tabs: bool) -> bool {
    #[cfg(test)]
    {
        let _ = (paths, open_in_tabs);
        false
    }
    #[cfg(not(test))]
    {
        let Some(first) = paths.first() else {
            return false;
        };

        #[cfg(windows)]
        let _launch_guard = WindowsLaunchMutex::acquire();

        if try_activate_existing_document(first) {
            return true;
        }
        if open_in_tabs {
            if try_open_in_existing_window(paths) {
                return true;
            }
            claim_startup_leader(paths);
        }
        false
    }
}

#[cfg(not(test))]
fn claim_startup_leader(paths: &[PathBuf]) {
    ensure_inbox_endpoint();
    let mut keys = Vec::new();
    let mut raw_paths = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        let key = normalize_document_key(path);
        if !keys.contains(&key) {
            keys.push(key);
            raw_paths.push(path.to_string_lossy().into_owned());
        }
    }
    if let Ok(mut state) = LOCAL.lock() {
        if state.hwnd == 0 {
            state.hwnd = PENDING_WINDOW_HANDLE;
        }
        state.focused = true;
        state.last_focused_ms = now_epoch_ms();
        state.documents = keys;
        state.paths = raw_paths;
        sync_local_record(&state);
    }
}

/// Attempts to route `paths` to an existing live Folio Flow window as new tabs,
/// preferring the foreground window and falling back to the most recently
/// focused window when all windows are in the background.
#[cfg(not(test))]
fn try_open_in_existing_window(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Some(dir) = instances_dir() else {
        return false;
    };
    try_open_in_existing_window_in(&dir, std::process::id(), paths, is_live_peer)
}

fn try_open_in_existing_window_in(
    dir: &Path,
    self_pid: u32,
    paths: &[PathBuf],
    is_live: impl FnMut(isize, u32) -> bool,
) -> bool {
    let peers = scan_other_live_windows_in(dir, self_pid, is_live);
    let Some(target) = select_target_window_for_tab(&peers) else {
        return false;
    };
    if write_open_tab_request(dir, target.pid, paths).is_err() {
        return false;
    }
    notify_inbox(target.pid);
    // The launching process still holds the foreground right Explorer just
    // granted. Ask the chosen window to restore now; a later self-focus from
    // a minimized window is ignored by Windows.
    request_foreground(target);
    true
}

/// If another live Folio Flow window currently holds foreground focus, forwards
/// `path` to that focused window as a new tab and returns `true`.
pub fn try_handoff_to_focused_peer(path: &Path) -> bool {
    #[cfg(test)]
    {
        let _ = path;
        false
    }
    #[cfg(not(test))]
    {
        let Some(dir) = instances_dir() else {
            return false;
        };
        let peers = scan_other_live_windows(&dir, std::process::id());
        let Some(target) = peers
            .iter()
            .filter(|peer| peer.focused)
            .max_by_key(|peer| (peer.last_focused_ms, peer.pid))
        else {
            return false;
        };
        let delivered = write_open_tab_request(&dir, target.pid, &[path.to_path_buf()]).is_ok();
        if delivered {
            notify_inbox(target.pid);
        }
        delivered
    }
}

/// Consumes any pending cross-window "open in tab" requests addressed to this
/// process, returning the paths in arrival order.
pub fn take_pending_open_requests() -> Vec<PathBuf> {
    if cfg!(test) {
        return Vec::new();
    }
    let Some(dir) = instances_dir() else {
        return Vec::new();
    };
    take_pending_open_requests_in(&dir, std::process::id())
}

fn take_pending_open_requests_in(dir: &Path, self_pid: u32) -> Vec<PathBuf> {
    let prefix = format!("open-tab-{self_pid}-");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
        })
        .collect();
    files.sort();

    let mut paths = Vec::new();
    for file in files {
        if let Ok(bytes) = fs::read(&file)
            && let Ok(req) = serde_json::from_slice::<OpenTabRequest>(&bytes)
            && req.version == PROTOCOL_VERSION
        {
            for raw in req.paths {
                let p = PathBuf::from(raw);
                if !p.as_os_str().is_empty() {
                    paths.push(p);
                }
            }
        }
        let _ = fs::remove_file(file);
    }
    paths
}

#[cfg(all(windows, not(test)))]
struct WindowsLaunchMutex(windows::Win32::Foundation::HANDLE);

#[cfg(all(windows, not(test)))]
impl WindowsLaunchMutex {
    fn acquire() -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        use windows::core::w;

        // SAFETY: `CreateMutexW` with a static null-terminated wide string and
        // `WaitForSingleObject` on the returned valid handle are FFI-safe.
        unsafe {
            let handle =
                CreateMutexW(None, false, w!("Local\\FolioFlow-SingleInstance-Launch")).ok()?;
            let wait = WaitForSingleObject(handle, 2_000);
            if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                Some(Self(handle))
            } else {
                let _ = CloseHandle(handle);
                None
            }
        }
    }
}

#[cfg(all(windows, not(test)))]
impl Drop for WindowsLaunchMutex {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;

        // SAFETY: `self.0` is an owned mutex handle acquired in `Self::acquire`.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(all(windows, not(test)))]
fn is_live_windows_pid(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` + `GetExitCodeProcess` + `CloseHandle` safely query
    // process liveness without modifying the target process.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut exit_code = 0_u32;
        let ok = GetExitCodeProcess(handle, &mut exit_code).is_ok()
            && exit_code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(handle);
        ok
    }
}

#[cfg(all(windows, not(test)))]
fn is_live_windows_hwnd(hwnd: isize, expected_pid: u32) -> bool {
    use std::ffi::c_void;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    if hwnd == PENDING_WINDOW_HANDLE {
        return is_live_windows_pid(expected_pid);
    }
    if hwnd == 0 {
        return false;
    }
    let hwnd = HWND(hwnd as *mut c_void);
    // SAFETY: `IsWindow` and `GetWindowThreadProcessId` validate any handle safely.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let mut pid = 0_u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == expected_pid
    }
}

fn request_foreground(record: &WindowRecord) {
    #[cfg(all(windows, not(test)))]
    {
        let _ = send_copy_data(record, RAISE_WINDOW_MAGIC, &[]);
    }
    #[cfg(not(all(windows, not(test))))]
    {
        let _ = record;
    }
}

#[cfg(all(windows, not(test)))]
fn send_activate_windows(record: &WindowRecord, payload: &[u8]) -> bool {
    send_copy_data(record, ACTIVATE_DOCUMENT_MAGIC, payload)
}

#[cfg(all(windows, not(test)))]
fn send_copy_data(record: &WindowRecord, magic: usize, payload: &[u8]) -> bool {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_COPYDATA,
    };

    if record.hwnd <= 0 {
        return false;
    }

    let hwnd = HWND(record.hwnd as *mut c_void);
    let copy_data = COPYDATASTRUCT {
        dwData: magic,
        cbData: payload.len() as u32,
        lpData: if payload.is_empty() {
            std::ptr::null_mut()
        } else {
            payload.as_ptr() as *mut c_void
        },
    };
    let mut result = 0_usize;

    // SAFETY: `copy_data` points to `payload` for the duration of the synchronous call.
    // An empty payload keeps `lpData` null and `cbData` at 0.
    unsafe {
        let _ = AllowSetForegroundWindow(record.pid);
        let sent = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&copy_data as *const COPYDATASTRUCT) as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            1500,
            Some(&mut result),
        );
        sent.0 != 0 && result == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_verbatim_case_and_relative_segments() {
        let a = normalize_path_string(r"\\?\F:\Docs\Book.PDF");
        let b = normalize_path_string("f:/docs/book.pdf");
        #[cfg(windows)]
        assert_eq!(a, b);
        #[cfg(windows)]
        assert_eq!(
            normalize_path_string(r"\\?\UNC\Server\Share\File.pdf"),
            r"\\server\share\file.pdf"
        );
        #[cfg(not(windows))]
        let _ = (a, b);
    }

    #[test]
    fn registry_prunes_dead_windows_and_matches_multi_document_records() {
        let dir = std::env::temp_dir().join(format!(
            "folio-instance-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let dead = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 1001,
            hwnd: 111,
            documents: vec!["f:\\docs\\target.pdf".into()],
            paths: vec!["F:\\Docs\\target.pdf".into()],
            focused: false,
            last_focused_ms: 100,
        };
        let multi_tab = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2002,
            hwnd: 222,
            documents: vec!["f:\\docs\\first.pdf".into(), "f:\\docs\\target.pdf".into()],
            paths: vec!["F:\\Docs\\first.pdf".into(), "F:\\Docs\\target.pdf".into()],
            focused: true,
            last_focused_ms: 200,
        };
        write_record(&dir, &dead).unwrap();
        write_record(&dir, &multi_tab).unwrap();

        let mut activated = Vec::new();
        let matched = find_and_activate_in(
            &dir,
            9999,
            "f:\\docs\\target.pdf",
            |hwnd, pid| hwnd == 222 && pid == 2002,
            |record| {
                activated.push(record.pid);
                true
            },
        );
        assert!(matched);
        assert_eq!(activated, [2002]);
        assert!(
            !record_path(&dir, 1001).exists(),
            "dead record should be pruned"
        );
        assert!(record_path(&dir, 2002).exists());

        // Non-matching document does not activate existing window.
        let unmatched = find_and_activate_in(
            &dir,
            9999,
            "f:\\docs\\other.pdf",
            |hwnd, pid| hwnd == 222 && pid == 2002,
            |_| panic!("should not activate for a different document"),
        );
        assert!(!unmatched);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn accept_activation_verifies_live_document_ownership() {
        let path = PathBuf::from(r"F:\Docs\Sample.pdf");
        let key = normalize_document_key(&path);
        set_open_documents([path.as_path()]);

        let valid = serde_json::to_vec(&ActivationCommand {
            version: PROTOCOL_VERSION,
            document: key,
            path: path.to_string_lossy().into_owned(),
        })
        .unwrap();
        assert!(accept_activation(&valid));

        let wrong = serde_json::to_vec(&ActivationCommand {
            version: PROTOCOL_VERSION,
            document: normalize_document_key(Path::new(r"F:\Docs\Other.pdf")),
            path: r"F:\Docs\Other.pdf".into(),
        })
        .unwrap();
        assert!(!accept_activation(&wrong));

        unregister_current_window();
        assert!(!accept_activation(&valid));
    }

    #[test]
    fn collect_merge_in_gathers_peer_paths_and_writes_close_signals() {
        let dir = std::env::temp_dir().join(format!(
            "folio-merge-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let self_rec = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 1000,
            hwnd: 10,
            documents: vec!["/docs/a.pdf".into()],
            paths: vec!["/docs/a.pdf".into()],
            focused: true,
            last_focused_ms: 300,
        };
        let peer_live = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2000,
            hwnd: 20,
            documents: vec!["/docs/b.pdf".into(), "/docs/c.pdf".into()],
            paths: vec!["/docs/b.pdf".into(), "/docs/c.pdf".into()],
            focused: false,
            last_focused_ms: 200,
        };
        let peer_dead = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 3000,
            hwnd: 30,
            documents: vec!["/docs/dead.pdf".into()],
            paths: vec!["/docs/dead.pdf".into()],
            focused: false,
            last_focused_ms: 100,
        };
        write_record(&dir, &self_rec).unwrap();
        write_record(&dir, &peer_live).unwrap();
        write_record(&dir, &peer_dead).unwrap();

        let paths = collect_merge_in(&dir, 1000, |_hwnd, pid| pid == 2000);
        assert_eq!(
            paths,
            vec![PathBuf::from("/docs/b.pdf"), PathBuf::from("/docs/c.pdf")]
        );
        assert!(
            merge_close_signal_path(&dir, 2000).exists(),
            "live peer should receive a merge-close signal"
        );
        assert!(
            !merge_close_signal_path(&dir, 1000).exists(),
            "current window must not signal itself"
        );
        assert!(
            !record_path(&dir, 3000).exists(),
            "dead peer record should be pruned"
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn select_target_window_prefers_focused_then_mru_and_delivers_open_requests() {
        let dir = std::env::temp_dir().join(format!(
            "folio-open-tab-route-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let bg_older = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2100,
            hwnd: 21,
            documents: vec!["/docs/old.pdf".into()],
            paths: vec!["/docs/old.pdf".into()],
            focused: false,
            last_focused_ms: 1_000,
        };
        let bg_newer = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2200,
            hwnd: 22,
            documents: vec!["/docs/new.pdf".into()],
            paths: vec!["/docs/new.pdf".into()],
            focused: false,
            last_focused_ms: 5_000,
        };
        let fg_win = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2300,
            hwnd: 23,
            documents: vec!["/docs/fg.pdf".into()],
            paths: vec!["/docs/fg.pdf".into()],
            focused: true,
            last_focused_ms: 3_000,
        };

        // 1. When a foreground window exists, prefer it even if another window had a higher timestamp.
        assert_eq!(
            select_target_window_for_tab(&[bg_older.clone(), bg_newer.clone(), fg_win.clone()])
                .map(|r| r.pid),
            Some(2300)
        );

        // 2. When all windows are in the background, pick the most recently focused (MRU) window.
        assert_eq!(
            select_target_window_for_tab(&[bg_older.clone(), bg_newer.clone()]).map(|r| r.pid),
            Some(2200)
        );

        // 3. End-to-end file handoff writes to the chosen target PID and is consumed once.
        write_record(&dir, &bg_older).unwrap();
        write_record(&dir, &bg_newer).unwrap();
        let routed = try_open_in_existing_window_in(
            &dir,
            9999,
            &[PathBuf::from("/docs/incoming.pdf")],
            |_hwnd, pid| pid == 2100 || pid == 2200,
        );
        assert!(routed);
        assert!(take_pending_open_requests_in(&dir, 2100).is_empty());
        assert_eq!(
            take_pending_open_requests_in(&dir, 2200),
            vec![PathBuf::from("/docs/incoming.pdf")]
        );
        assert!(take_pending_open_requests_in(&dir, 2200).is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn inbox_signal_wakes_the_listener_and_the_open_request_is_still_consumed_once() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let dir = std::env::temp_dir().join(format!(
            "folio-inbox-wake-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let incoming = PathBuf::from("/docs/from-another-process.pdf");
        write_open_tab_request(&dir, std::process::id(), std::slice::from_ref(&incoming)).unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let hits = Arc::new(AtomicUsize::new(0));
        let seen_sink = seen.clone();
        let hits_sink = hits.clone();
        let request_dir = dir.clone();
        install_inbox_listener(Box::new(move || {
            let got = take_pending_open_requests_in(&request_dir, std::process::id());
            seen_sink.lock().expect("seen").extend(got);
            hits_sink.fetch_add(1, Ordering::SeqCst);
        }));

        notify_inbox(std::process::id());
        let started = Instant::now();
        while hits.load(Ordering::SeqCst) == 0 && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "the inbox signal did not wake the listener"
        );
        assert_eq!(seen.lock().expect("seen").as_slice(), &[incoming]);
        assert!(take_pending_open_requests_in(&dir, std::process::id()).is_empty());

        notify_inbox(std::process::id());
        let started = Instant::now();
        while hits.load(Ordering::SeqCst) < 2 && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            hits.load(Ordering::SeqCst) >= 2,
            "a second signal should wake the listener again"
        );

        fs::remove_dir_all(&dir).unwrap();
    }
}
