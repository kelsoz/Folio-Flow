//! Cross-window open-document registry and activation handoff.
//!
//! Each running window advertises the canonical keys of all documents it holds
//! (currently 0 or 1; future multi-tab windows simply list every open tab) in a
//! per-process JSON file. When a new process is launched for a PDF that is
//! already open in a live window, it hands focus over via `WM_COPYDATA` carrying
//! the target document key and exits without creating a duplicate window.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
/// Identifies Folio Flow document-activation `WM_COPYDATA` payloads.
#[cfg(windows)]
pub const ACTIVATE_DOCUMENT_MAGIC: usize = 0x464F_4C31;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowRecord {
    pub version: u32,
    pub pid: u32,
    pub hwnd: isize,
    /// Normalized canonical keys of documents open (or currently opening) in
    /// this window. Forward-compatible with multi-tab windows.
    pub documents: Vec<String>,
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

#[derive(Default)]
struct LocalWindow {
    hwnd: isize,
    documents: Vec<String>,
}

static LOCAL: LazyLock<Mutex<LocalWindow>> = LazyLock::new(Default::default);
static ACTIVATION_SINK: LazyLock<Mutex<Option<ActivationSink>>> = LazyLock::new(Default::default);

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

#[cfg_attr(not(windows), allow(dead_code))]
pub fn set_window_handle(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    if let Ok(mut state) = LOCAL.lock()
        && state.hwnd != hwnd
    {
        state.hwnd = hwnd;
        sync_local_record(&state);
    }
}

/// Updates the list of documents currently owned by this window (open and/or
/// opening). Multi-tab windows simply pass all tab paths here.
pub fn set_open_documents<'a>(paths: impl IntoIterator<Item = &'a Path>) {
    let mut keys = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        let key = normalize_document_key(path);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if let Ok(mut state) = LOCAL.lock()
        && state.documents != keys
    {
        state.documents = keys;
        sync_local_record(&state);
    }
}

pub fn unregister_current_window() {
    if let Ok(mut state) = LOCAL.lock() {
        state.hwnd = 0;
        state.documents.clear();
        sync_local_record(&state);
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

#[cfg(all(windows, not(test)))]
fn is_live_windows_hwnd(hwnd: isize, expected_pid: u32) -> bool {
    use std::ffi::c_void;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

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

#[cfg(all(windows, not(test)))]
fn send_activate_windows(record: &WindowRecord, payload: &[u8]) -> bool {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_COPYDATA,
    };

    let hwnd = HWND(record.hwnd as *mut c_void);
    let copy_data = COPYDATASTRUCT {
        dwData: ACTIVATE_DOCUMENT_MAGIC,
        cbData: payload.len() as u32,
        lpData: payload.as_ptr() as *mut c_void,
    };
    let mut result = 0_usize;

    // SAFETY: `copy_data` points to `payload` for the duration of the synchronous call.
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
        };
        let multi_tab = WindowRecord {
            version: PROTOCOL_VERSION,
            pid: 2002,
            hwnd: 222,
            documents: vec!["f:\\docs\\first.pdf".into(), "f:\\docs\\target.pdf".into()],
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
}
