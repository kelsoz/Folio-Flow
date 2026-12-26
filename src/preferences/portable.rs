//! Windows portable profile. The marker is outside the AppData profile, so
//! moving an entire application directory preserves its chosen storage mode.
//! A running process never changes its root: the next launch migrates durable
//! files after all readers of both profiles have exited.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use super::default_directory;
#[cfg(not(test))]
use std::sync::{LazyLock, atomic::AtomicBool};

#[cfg(not(test))]
const DATA_DIRECTORY: &str = "Folio Flow Data";
const MARKER: &str = "portable-mode.txt";
const PROFILE_LOCK: &str = ".profile.lock";
const FILE_SHARE_READ: u32 = 1;
// Intentionally do not copy runtime IPC, cache, logs or temporary files.
const DURABLE_FILES: &[&str] = &[
    "theme.txt",
    "language.txt",
    "remember.txt",
    "open-in-tabs.txt",
    "single-page-wheel.txt",
    "left-button.txt",
    "window.json",
    "sidebar-width.txt",
    "reading-defaults.json",
    "export.json",
    "print.json",
    "print-presets.json",
    "hidden.json",
    "quit-tabs.json",
    "recent.json",
    "pinned.json",
    "reading.json",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    AppData,
    Portable,
    EnablePending,
    DisablePending,
}

impl Mode {
    fn active(self) -> bool {
        matches!(self, Self::Portable | Self::DisablePending)
    }
    fn requested(self) -> bool {
        matches!(self, Self::Portable | Self::EnablePending)
    }
    fn stable(enabled: bool) -> Self {
        if enabled {
            Self::Portable
        } else {
            Self::AppData
        }
    }
    fn transition(active: bool, requested: bool) -> Self {
        if active == requested {
            Self::stable(active)
        } else if requested {
            Self::EnablePending
        } else {
            Self::DisablePending
        }
    }
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::AppData => b"off\n",
            Self::Portable => b"on\n",
            Self::EnablePending => b"enable-pending\n",
            Self::DisablePending => b"disable-pending\n",
        }
    }
}

#[cfg(not(test))]
fn local_directory() -> io::Result<PathBuf> {
    std::env::current_exe()?
        .parent()
        .map(|p| p.join(DATA_DIRECTORY))
        .ok_or_else(|| io::Error::other("No executable directory"))
}

fn read_mode(local: &Path) -> Mode {
    match fs::read_to_string(local.join(MARKER)) {
        Ok(raw) => match raw.trim() {
            "off" => Mode::AppData,
            "on" => Mode::Portable,
            "enable-pending" => Mode::EnablePending,
            "disable-pending" => Mode::DisablePending,
            _ => {
                // Fail closed if the marker is damaged; don't start writing to
                // the user's AppData when a portable profile may be active.
                log::warn!("Unrecognized portable mode marker");
                Mode::Portable
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Mode::AppData,
        Err(error) => {
            log::warn!("Could not read portable mode marker: {error}");
            Mode::Portable
        }
    }
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn temp_sibling(path: &Path) -> PathBuf {
    let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("tmp-{}-{seq}", std::process::id()))
}

/// Use a same-directory temporary and a replacing rename. Never fall back to
/// overwriting a live settings file in place after a failed rename.
fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(io::Error::other("No parent directory"));
    };
    fs::create_dir_all(parent)?;
    let temp = temp_sibling(path);
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn write_mode(local: &Path, mode: Mode) -> io::Result<()> {
    atomic_write(&local.join(MARKER), mode.bytes())
}

fn test_writable(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let probe = temp_sibling(&root.join(".write-probe"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    let result = file.write_all(b"ok").and_then(|()| file.sync_all());
    drop(file);
    let cleanup = fs::remove_file(probe);
    result.and(cleanup)
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn migration_backup_dir(target: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    target
        .join("profile-migration-backups")
        .join(format!("{stamp}-{}", std::process::id()))
}

/// Source files remain untouched. Any differing destination data is retained
/// in a single migration snapshot before replacing it; no backup is created
/// if all existing data is identical. Keep files missing from the source.
fn migrate(source: &Path, target: &Path) -> io::Result<()> {
    let mut changes = Vec::new();
    for name in DURABLE_FILES {
        let Some(source_bytes) = read_optional(&source.join(name))? else {
            continue;
        };
        let target_bytes = read_optional(&target.join(name))?;
        if target_bytes.as_ref() != Some(&source_bytes) {
            changes.push((*name, source_bytes, target_bytes));
        }
    }
    let backup = migration_backup_dir(target);
    for (name, _, old) in &changes {
        if let Some(bytes) = old {
            atomic_write(&backup.join(name), bytes)?;
        }
    }
    // The destination stays inactive unless every write and the marker update
    // succeed. Roll back on failure while the source is still intact.
    for (written, (name, bytes, _)) in changes.iter().enumerate() {
        if let Err(error) = atomic_write(&target.join(name), bytes) {
            for (name, _, old) in &changes[..written] {
                let path = target.join(name);
                match old {
                    Some(bytes) => {
                        let _ = atomic_write(&path, bytes);
                    }
                    None => {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
            return Err(error);
        }
    }
    Ok(())
}

/// Each new process holds a shared read handle for its entire lifetime. A
/// profile migration requires exclusive handles to both source and target,
/// preventing another window from saving while files are copied.
fn profile_lock(root: &Path, exclusive: bool) -> io::Result<File> {
    fs::create_dir_all(root)?;
    let path = root.join(PROFILE_LOCK);
    if !path.exists() {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => drop(file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    OpenOptions::new()
        .read(true)
        .write(exclusive)
        .share_mode(if exclusive { 0 } else { FILE_SHARE_READ })
        .open(path)
}

#[cfg(not(test))]
struct SelectionMutex(windows::Win32::Foundation::HANDLE);

#[cfg(not(test))]
impl SelectionMutex {
    fn acquire() -> io::Result<Self> {
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        use windows::core::w;
        // SAFETY: valid null-terminated name; the acquired handle is held until Drop.
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\FolioFlow-Profile-Selection"))
                .map_err(io::Error::other)?;
            let wait = WaitForSingleObject(handle, 10_000);
            if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                Ok(Self(handle))
            } else {
                let _ = CloseHandle(handle);
                Err(io::Error::other(
                    "Another Folio Flow profile migration is in progress",
                ))
            }
        }
    }
}

#[cfg(not(test))]
impl Drop for SelectionMutex {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        // SAFETY: this instance owns the mutex handle and acquisition.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(not(test))]
struct Profile {
    root: Option<PathBuf>,
    portable: bool,
    requested: AtomicBool,
    _lock: Option<File>,
}

#[cfg(not(test))]
impl Profile {
    fn open() -> Self {
        let normal = default_directory();
        let local = local_directory().ok();
        let selection = SelectionMutex::acquire().ok();
        let mut mode = local.as_deref().map(read_mode).unwrap_or_default();
        if let (Some(normal), Some(local)) = (&normal, &local)
            && selection.is_some()
            && mode.active() != mode.requested()
        {
            // In addition to locks held by recent versions, probe the existing
            // window registry for older builds still using these profiles.
            let (source, target) = if mode.active() {
                (local, normal)
            } else {
                (normal, local)
            };
            if !crate::instance::profile_has_live_windows(source)
                && !crate::instance::profile_has_live_windows(target)
            {
                let transition = (|| {
                    let _source = profile_lock(source, true)?;
                    let _target = profile_lock(target, true)?;
                    migrate(source, target)?;
                    let stable = Mode::stable(mode.requested());
                    write_mode(local, stable)?;
                    Ok::<_, io::Error>(stable)
                })();
                match transition {
                    Ok(stable) => mode = stable,
                    Err(error) => log::warn!("Portable mode migration deferred: {error}"),
                }
            }
        }
        let portable = mode.active();
        let root = if portable { local } else { normal };
        let lock = root
            .as_deref()
            .and_then(|root| match profile_lock(root, false) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    log::warn!("Could not lock Folio Flow profile: {error}");
                    None
                }
            });
        // Do not silently fall back to another directory if a portable drive
        // is unavailable or a migration has the requested profile locked.
        let root = if lock.is_some() { root } else { None };
        Self {
            root,
            portable,
            requested: AtomicBool::new(mode.requested()),
            _lock: lock,
        }
    }
}

#[cfg(not(test))]
static PROFILE: LazyLock<Profile> = LazyLock::new(Profile::open);

pub(super) fn directory() -> Option<PathBuf> {
    #[cfg(test)]
    {
        default_directory()
    }
    #[cfg(not(test))]
    {
        PROFILE.root.clone()
    }
}

pub(super) fn active() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        PROFILE.portable
    }
}

pub(super) fn requested() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        PROFILE.requested.load(Ordering::Relaxed)
    }
}

pub(super) fn request(enabled: bool) -> io::Result<()> {
    #[cfg(test)]
    {
        let _ = enabled;
        Ok(())
    }
    #[cfg(not(test))]
    {
        let local = local_directory()?;
        let normal =
            default_directory().ok_or_else(|| io::Error::other("No user config directory"))?;
        let active = active();
        let _selection = SelectionMutex::acquire()?;
        if PROFILE.root.is_none() {
            return Err(io::Error::other(
                "Profile is unavailable; restart Folio Flow",
            ));
        }
        // An older window may have a different active mode. Never override its
        // completed migration or write settings into an unexpected profile.
        let previous = read_mode(&local);
        if active != previous.active() {
            return Err(io::Error::other("Profile changed; restart Folio Flow"));
        }
        if previous.requested() == enabled {
            PROFILE.requested.store(enabled, Ordering::Relaxed);
            return Ok(());
        }
        test_writable(&local)?;
        if active != enabled {
            test_writable(&normal)?;
        }
        write_mode(&local, Mode::transition(active, enabled))?;
        PROFILE.requested.store(enabled, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_marker_and_transition_are_explicit() {
        let dir =
            std::env::temp_dir().join(format!("folio-portable-marker-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_mode(&dir), Mode::AppData);
        assert_eq!(Mode::transition(false, true), Mode::EnablePending);
        write_mode(&dir, Mode::EnablePending).unwrap();
        assert!(!read_mode(&dir).active());
        assert!(read_mode(&dir).requested());
        write_mode(&dir, Mode::Portable).unwrap();
        assert!(read_mode(&dir).active());
        write_mode(&dir, Mode::DisablePending).unwrap();
        assert!(read_mode(&dir).active());
        assert!(!read_mode(&dir).requested());
        write_mode(&dir, Mode::AppData).unwrap();
        assert!(!read_mode(&dir).active());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn portable_migration_preserves_source_and_destination_conflicts() {
        let root =
            std::env::temp_dir().join(format!("folio-portable-migration-{}", std::process::id()));
        let source = root.join("source");
        let target = root.join("target");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("reading.json"), b"new").unwrap();
        fs::write(source.join("hidden.json"), b"same").unwrap();
        fs::write(source.join("cache.bin"), b"do not copy").unwrap();
        fs::write(target.join("reading.json"), b"old").unwrap();
        fs::write(target.join("hidden.json"), b"same").unwrap();
        fs::write(target.join("print.json"), b"keep").unwrap();
        migrate(&source, &target).unwrap();
        assert_eq!(fs::read(source.join("reading.json")).unwrap(), b"new");
        assert_eq!(fs::read(target.join("reading.json")).unwrap(), b"new");
        assert_eq!(fs::read(target.join("print.json")).unwrap(), b"keep");
        assert!(!target.join("cache.bin").exists());
        let backup = fs::read_dir(target.join("profile-migration-backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(backup.join("reading.json")).unwrap(), b"old");
        assert!(!backup.join("hidden.json").exists());
        migrate(&source, &target).unwrap();
        assert_eq!(
            fs::read_dir(target.join("profile-migration-backups"))
                .unwrap()
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn portable_profile_readers_block_migration_until_all_exit() {
        let root = std::env::temp_dir().join(format!("folio-portable-lock-{}", std::process::id()));
        test_writable(&root).unwrap();
        let reader = profile_lock(&root, false).unwrap();
        let other = profile_lock(&root, false).unwrap();
        assert!(profile_lock(&root, true).is_err());
        drop(reader);
        assert!(profile_lock(&root, true).is_err());
        drop(other);
        let exclusive = profile_lock(&root, true).unwrap();
        assert!(profile_lock(&root, false).is_err());
        drop(exclusive);
        fs::remove_dir_all(root).unwrap();
    }
}
