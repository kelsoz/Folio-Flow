//! Handing the addresses a document links to over to the system.
//!
//! A document is not to be trusted with what it has opened: an address may
//! name a program, a file on this machine or one on a share as easily as a
//! web page. Only web pages and mail addresses get through, and only in a
//! form that cannot be read as anything more.

/// Explicit settings action; never reachable through a PDF hyperlink.
#[cfg(windows)]
pub fn default_pdf() -> std::io::Result<()> {
    let exe = normalize_exe_path(&std::env::current_exe()?);
    write_pdf_registration(&exe)?;
    notify_associations_changed();
    // Leave the protected .pdf UserChoice to Windows and the user.
    launch("ms-settings:defaultapps?registeredAppUser=Folio%20Flow")
}

#[cfg(not(windows))]
pub fn default_pdf() -> std::io::Result<()> {
    Err(std::io::Error::other(crate::i18n::pick(
        "此入口仅支持 Windows",
        "This option is only supported on Windows",
    )))
}

/// Repairs an existing per-user PDF registration if the previously registered
/// executable was moved/deleted or is missing companion keys (such as
/// `DefaultIcon`, `Capabilities\ApplicationIcon`, or `.pdf\OpenWithProgids`).
///
/// Never registers a brand-new association on its own, never overwrites a
/// different still-valid installation, and never touches Windows' protected
/// `.pdf\UserChoice` key.
#[cfg(windows)]
pub fn repair_pdf_association_if_needed() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = normalize_exe_path(&exe);
    let should_repair = needs_association_repair(&exe, read_hkcu_string, |path| {
        std::path::Path::new(path).is_file()
    });
    if !should_repair {
        return;
    }
    match write_pdf_registration(&exe) {
        Ok(()) => notify_associations_changed(),
        Err(error) => log::warn!("could not refresh PDF file association: {error}"),
    }
}

#[cfg(not(windows))]
pub fn repair_pdf_association_if_needed() {}

const PDF_PROGID: &str = "FolioFlow.PDF";
const APP_DISPLAY_NAME: &str = "Folio Flow";
const APP_DESCRIPTION: &str = "PDF reader and page editor";
const DEFAULT_EXE_NAME: &str = "Folio Flow.exe";
const CAPABILITIES_KEY: &str = r"Software\Folio Flow\Capabilities";

#[cfg(any(windows, test))]
fn normalize_exe_path(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    strip_verbatim_prefix(&raw)
}

#[cfg(any(windows, test))]
fn strip_verbatim_prefix(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(verbatim) = raw.strip_prefix(r"\\?\") {
        verbatim.to_owned()
    } else {
        raw.to_owned()
    }
}

#[cfg(any(windows, test))]
fn exe_file_name(exe_path: &str) -> &str {
    exe_path
        .rsplit(['\\', '/'])
        .next()
        .filter(|name| !name.is_empty() && name.to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or(DEFAULT_EXE_NAME)
}

#[cfg(any(windows, test))]
fn registration_entries(exe_path: &str) -> Vec<(String, String, String)> {
    let exe_name = exe_file_name(exe_path);
    let command = format!("\"{exe_path}\" \"%1\"");
    let print_command = format!("\"{exe_path}\" \"%1\" --print");
    // Index 0 is the application icon (`folio.ico`); index 1 is the associated
    // PDF document icon (`pdf-doc.ico`).
    let app_icon = format!("\"{exe_path}\",0");
    let doc_icon = format!("\"{exe_path}\",1");
    let progid_key = format!(r"Software\Classes\{PDF_PROGID}");
    let app_key = format!(r"Software\Classes\Applications\{exe_name}");

    let mut entries = vec![
        (progid_key.clone(), String::new(), "Folio Flow PDF".into()),
        (
            format!(r"{progid_key}\DefaultIcon"),
            String::new(),
            doc_icon.clone(),
        ),
        (
            format!(r"{progid_key}\shell\open\command"),
            String::new(),
            command.clone(),
        ),
        (
            format!(r"{progid_key}\shell\print\command"),
            String::new(),
            print_command.clone(),
        ),
        (
            format!(r"{progid_key}\Application"),
            "ApplicationName".into(),
            APP_DISPLAY_NAME.into(),
        ),
        (
            format!(r"{progid_key}\Application"),
            "ApplicationDescription".into(),
            APP_DESCRIPTION.into(),
        ),
        (
            format!(r"{progid_key}\Application"),
            "ApplicationIcon".into(),
            app_icon.clone(),
        ),
        (
            r"Software\Classes\.pdf\OpenWithProgids".into(),
            PDF_PROGID.into(),
            String::new(),
        ),
        (
            app_key.clone(),
            "FriendlyAppName".into(),
            APP_DISPLAY_NAME.into(),
        ),
        (format!(r"{app_key}\DefaultIcon"), String::new(), doc_icon),
        (
            format!(r"{app_key}\SupportedTypes"),
            ".pdf".into(),
            String::new(),
        ),
        (
            format!(r"{app_key}\shell\open\command"),
            String::new(),
            command,
        ),
        (
            format!(r"{app_key}\shell\print\command"),
            String::new(),
            print_command,
        ),
        (
            CAPABILITIES_KEY.into(),
            "ApplicationName".into(),
            APP_DISPLAY_NAME.into(),
        ),
        (
            CAPABILITIES_KEY.into(),
            "ApplicationDescription".into(),
            APP_DESCRIPTION.into(),
        ),
        (CAPABILITIES_KEY.into(), "ApplicationIcon".into(), app_icon),
        (
            format!(r"{CAPABILITIES_KEY}\FileAssociations"),
            ".pdf".into(),
            PDF_PROGID.into(),
        ),
        (
            r"Software\RegisteredApplications".into(),
            APP_DISPLAY_NAME.into(),
            CAPABILITIES_KEY.into(),
        ),
    ];
    for ext in crate::formats::IMAGES {
        let extension = format!(".{ext}");
        entries.push((
            format!(r"{app_key}\SupportedTypes"),
            extension.clone(),
            String::new(),
        ));
        entries.push((
            format!(r"{CAPABILITIES_KEY}\FileAssociations"),
            extension.clone(),
            "FolioFlow.Image".into(),
        ));
        entries.push((
            format!(r"Software\Classes\{extension}\OpenWithProgids"),
            "FolioFlow.Image".into(),
            String::new(),
        ));
    }
    entries.push((
        r"Software\Classes\FolioFlow.Image".into(),
        String::new(),
        "Image".into(),
    ));
    entries.push((
        r"Software\Classes\FolioFlow.Image\shell\open\command".into(),
        String::new(),
        format!("\"{exe_path}\" \"%1\""),
    ));
    entries
}

#[cfg(any(windows, test))]
fn extract_command_executable(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        &rest[..end]
    } else {
        trimmed.split_whitespace().next()?
    };
    let cleaned = strip_verbatim_prefix(raw.trim());
    (!cleaned.is_empty()).then_some(cleaned)
}

#[cfg(any(windows, test))]
fn same_windows_path(left: &str, right: &str) -> bool {
    let left = strip_verbatim_prefix(left).replace('/', r"\");
    let right = strip_verbatim_prefix(right).replace('/', r"\");
    left.eq_ignore_ascii_case(&right)
}

#[cfg(any(windows, test))]
fn needs_association_repair(
    current_exe: &str,
    read_value: impl Fn(&str, &str) -> Option<String>,
    path_exists: impl Fn(&str) -> bool,
) -> bool {
    let exe_name = exe_file_name(current_exe);
    let progid_cmd_key = format!(r"Software\Classes\{PDF_PROGID}\shell\open\command");
    let app_cmd_key = format!(r"Software\Classes\Applications\{exe_name}\shell\open\command");

    let progid_cmd = read_value(&progid_cmd_key, "");
    let app_cmd = read_value(&app_cmd_key, "");
    let registered_cap = read_value(r"Software\RegisteredApplications", APP_DISPLAY_NAME);

    if progid_cmd.is_none() && app_cmd.is_none() && registered_cap.is_none() {
        return false;
    }

    let progid_exe = progid_cmd.as_deref().and_then(extract_command_executable);
    let app_exe = app_cmd.as_deref().and_then(extract_command_executable);

    // Repair broken or dangling registrations immediately (for example, when a
    // portable copy was moved, renamed, or upgraded from a deleted folder).
    if progid_cmd.is_some() && progid_exe.as_deref().is_none_or(|path| !path_exists(path)) {
        return true;
    }
    if app_cmd.is_some() && app_exe.as_deref().is_none_or(|path| !path_exists(path)) {
        return true;
    }
    if registered_cap.is_some() && progid_cmd.is_none() {
        return true;
    }

    // If the registered command already points to this executable, ensure all
    // companion keys (icons, OpenWithProgids, Capabilities) are up to date.
    let targets_current = progid_exe
        .as_deref()
        .is_some_and(|path| same_windows_path(path, current_exe))
        || app_exe
            .as_deref()
            .is_some_and(|path| same_windows_path(path, current_exe));

    if !targets_current {
        return false;
    }

    registration_entries(current_exe)
        .iter()
        .any(|(key, name, expected)| read_value(key, name).as_deref() != Some(expected.as_str()))
}

#[cfg(windows)]
fn encode_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
fn write_pdf_registration(exe_path: &str) -> std::io::Result<()> {
    for (key, name, value) in registration_entries(exe_path) {
        write_hkcu_string(&key, &name, &value)?;
    }
    Ok(())
}

#[cfg(windows)]
fn write_hkcu_string(subkey: &str, name: &str, value: &str) -> std::io::Result<()> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;

    let subkey_wide = encode_wide(subkey);
    let name_wide = (!name.is_empty()).then(|| encode_wide(name));
    let value_wide = encode_wide(value);
    let value_bytes = unsafe {
        std::slice::from_raw_parts(
            value_wide.as_ptr().cast::<u8>(),
            std::mem::size_of_val(value_wide.as_slice()),
        )
    };

    let mut handle = HKEY::default();
    let create_status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut handle,
            None,
        )
    };
    if create_status.is_err() {
        return Err(std::io::Error::from_raw_os_error(create_status.0 as i32));
    }

    let set_status = unsafe {
        RegSetValueExW(
            handle,
            name_wide
                .as_ref()
                .map_or(PCWSTR::null(), |wide| PCWSTR(wide.as_ptr())),
            None,
            REG_SZ,
            Some(value_bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(handle);
    }

    if set_status.is_err() {
        return Err(std::io::Error::from_raw_os_error(set_status.0 as i32));
    }
    Ok(())
}

#[cfg(windows)]
fn read_hkcu_string(subkey: &str, name: &str) -> Option<String> {
    use std::ffi::c_void;

    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let subkey_wide = encode_wide(subkey);
    let name_wide = (!name.is_empty()).then(|| encode_wide(name));
    let value_ptr = name_wide
        .as_ref()
        .map_or(PCWSTR::null(), |wide| PCWSTR(wide.as_ptr()));

    let mut byte_len = 0_u32;
    let query_status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            value_ptr,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if query_status.is_err() {
        return None;
    }
    if byte_len < 2 {
        return Some(String::new());
    }

    let mut buffer = vec![0_u16; (byte_len as usize).div_ceil(2)];
    let mut actual_len = (buffer.len() * 2) as u32;
    let read_status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            value_ptr,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut actual_len),
        )
    };
    if read_status.is_err() {
        return None;
    }

    let units = (actual_len as usize) / 2;
    let slice = &buffer[..units.min(buffer.len())];
    let end = slice
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(slice.len());
    Some(String::from_utf16_lossy(&slice[..end]))
}

#[cfg(windows)]
fn notify_associations_changed() {
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

/// An address that is safe to open.
#[derive(Debug, PartialEq)]
pub struct Address(String);

impl Address {
    /// `None` unless the address is a web page or a mail address.
    pub fn parse(uri: &str) -> Option<Self> {
        let uri = uri.trim();
        let (scheme, rest) = uri.split_once(':')?;
        let scheme = scheme.to_ascii_lowercase();

        let named = match scheme.as_str() {
            "http" | "https" => rest.strip_prefix("//").and_then(|rest| rest.chars().next()),
            "mailto" => rest.chars().next(),
            _ => None,
        };

        if !named.is_some_and(|first| !matches!(first, '/' | '?' | '#')) {
            return None;
        }

        let mut address = scheme;

        address.push(':');

        // Whatever could end the address early where it is passed on, or be
        // read there as something else, goes in escaped.
        for byte in rest.bytes() {
            if byte.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&byte) {
                address.push(byte as char);
            } else {
                address.push_str(&format!("%{byte:02X}"));
            }
        }

        Some(Self(address))
    }

    /// The part of the address that says where it leads: the site, without
    /// any name it is signed in under, or whom the mail is to.
    pub fn place(&self) -> &str {
        match self.0.strip_prefix("mailto:") {
            Some(to) => to.split('?').next().unwrap_or(to),
            None => {
                let site = self.0.split_once("//").map_or("", |(_, rest)| rest);
                let site = site.split(['/', '?', '#']).next().unwrap_or(site);

                site.rsplit('@').next().unwrap_or(site)
            }
        }
    }

    /// Opens the address in the program the system has for it. Finding and
    /// starting that program can take a moment, so it happens on a thread of
    /// its own; if it cannot be done, nothing happens.
    pub fn open(self) {
        let _ = std::thread::Builder::new()
            .name("open-link".into())
            .spawn(move || launch(&self.0));
    }
}

#[cfg(windows)]
fn launch(address: &str) -> std::io::Result<()> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = address.encode_utf16().chain([0]).collect();

    unsafe {
        // The shell may hand the address to a COM object.
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);

        let result = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );

        if com.is_ok() {
            CoUninitialize();
        }
        let code = result.0 as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "Windows shell launch failed ({code})"
            )))
        }
    }
}

#[cfg(not(windows))]
fn launch(address: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    let status = Command::new("xdg-open")
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("Could not open system handler"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_launch_probe_when_requested() {
        if std::env::var_os("FOLIO_SETTINGS_LAUNCH_PROBE").is_some() {
            launch("ms-settings:defaultapps?registeredAppUser=Folio%20Flow").unwrap();
        }
    }

    fn opened(uri: &str) -> Option<String> {
        Address::parse(uri).map(|address| address.0)
    }

    #[test]
    fn opens_web_pages_and_mail_only() {
        assert_eq!(
            opened(" HTTPS://example.com/a?b=c#d "),
            Some("https://example.com/a?b=c#d".into())
        );
        assert_eq!(
            opened("http://example.com"),
            Some("http://example.com".into())
        );
        assert_eq!(
            opened("mailto:someone@example.com?subject=Hi"),
            Some("mailto:someone@example.com?subject=Hi".into())
        );

        for uri in [
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "\\\\server\\share\\run.bat",
            "javascript:alert(1)",
            "ms-settings:display",
            "search-ms:query=x",
            "example.com",
            "https:example.com",
            "https://",
            "https:///etc/passwd",
            "mailto:",
            "",
        ] {
            assert_eq!(opened(uri), None, "{uri:?}");
        }
    }

    #[test]
    fn escapes_what_could_be_read_as_more_than_an_address() {
        assert_eq!(
            opened("https://example.com/a b\" --flag\u{e9}\n"),
            Some("https://example.com/a%20b%22%20--flag%C3%A9".into())
        );
    }

    #[test]
    fn names_the_place_an_address_leads_to() {
        let place = |uri: &str| Address::parse(uri).map(|address| address.place().to_owned());

        assert_eq!(
            place("https://example.com/a/b?c"),
            Some("example.com".into())
        );
        // Not the site it is made to look like.
        assert_eq!(
            place("https://example.com@elsewhere.test/"),
            Some("elsewhere.test".into())
        );
        assert_eq!(
            place("mailto:someone@example.com?subject=Hi"),
            Some("someone@example.com".into())
        );
    }

    #[test]
    fn registration_entries_include_icons_open_with_and_actual_exe_name() {
        let exe = r"D:\软件\Folio Flow\Folio Flow Portable.exe";
        let entries = registration_entries(exe);
        let lookup = |key: &str, name: &str| {
            entries
                .iter()
                .find(|(k, n, _)| k == key && n == name)
                .map(|(_, _, v)| v.as_str())
        };

        let expected_cmd = format!("\"{exe}\" \"%1\"");
        for ext in crate::formats::IMAGES {
            let key = format!(r"Software\Classes\.{ext}\OpenWithProgids");
            assert_eq!(lookup(&key, "FolioFlow.Image"), Some(""));
        }
        assert_eq!(
            lookup(r"Software\Classes\FolioFlow.Image\shell\open\command", ""),
            Some(expected_cmd.as_str())
        );
        let expected_app_icon = format!("\"{exe}\",0");
        let expected_doc_icon = format!("\"{exe}\",1");

        assert_eq!(
            lookup(r"Software\Classes\FolioFlow.PDF\DefaultIcon", ""),
            Some(expected_doc_icon.as_str())
        );
        assert_eq!(
            lookup(r"Software\Classes\FolioFlow.PDF\shell\open\command", ""),
            Some(expected_cmd.as_str())
        );
        assert_eq!(
            lookup(
                r"Software\Classes\FolioFlow.PDF\Application",
                "ApplicationIcon"
            ),
            Some(expected_app_icon.as_str())
        );
        assert_eq!(
            lookup(r"Software\Classes\.pdf\OpenWithProgids", "FolioFlow.PDF"),
            Some("")
        );
        assert_eq!(
            lookup(
                r"Software\Classes\Applications\Folio Flow Portable.exe\DefaultIcon",
                ""
            ),
            Some(expected_doc_icon.as_str())
        );
        assert_eq!(
            lookup(
                r"Software\Classes\Applications\Folio Flow Portable.exe\shell\open\command",
                ""
            ),
            Some(expected_cmd.as_str())
        );
        assert_eq!(
            lookup(r"Software\Folio Flow\Capabilities", "ApplicationIcon"),
            Some(expected_app_icon.as_str())
        );
        assert_eq!(
            lookup(r"Software\RegisteredApplications", "Folio Flow"),
            Some(r"Software\Folio Flow\Capabilities")
        );
    }

    #[test]
    fn normalizes_verbatim_prefixes_and_extracts_command_executables() {
        assert_eq!(
            strip_verbatim_prefix(r"\\?\D:\Apps\Folio Flow\Folio Flow.exe"),
            r"D:\Apps\Folio Flow\Folio Flow.exe"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\Folio Flow.exe"),
            r"\\server\share\Folio Flow.exe"
        );
        assert_eq!(
            extract_command_executable(r#""C:\Users\Alice\Folio Flow\Folio Flow.exe" "%1""#),
            Some(r"C:\Users\Alice\Folio Flow\Folio Flow.exe".into())
        );
        assert_eq!(
            extract_command_executable(r"C:\Tools\folio.exe %1"),
            Some(r"C:\Tools\folio.exe".into())
        );
        assert_eq!(extract_command_executable("   "), None);
    }

    #[test]
    fn repair_detection_heals_stale_paths_and_missing_keys_without_hijacking() {
        use std::collections::HashMap;

        let current = r"D:\Apps\Folio Flow\Folio Flow.exe";
        let old_deleted = r"C:\Users\Alice\Downloads\Folio Flow 0.4.2\Folio Flow.exe";
        let other_live = r"E:\Daily\Folio Flow\Folio Flow.exe";

        // 1. Never registered: leave untouched.
        assert!(!needs_association_repair(
            current,
            |_, _| None,
            |p| p == current
        ));

        // 2. Registered ProgID points to deleted/moved folder -> must repair.
        let mut stale_progid = HashMap::new();
        stale_progid.insert(
            (
                r"Software\Classes\FolioFlow.PDF\shell\open\command".to_string(),
                String::new(),
            ),
            format!("\"{old_deleted}\" \"%1\""),
        );
        assert!(needs_association_repair(
            current,
            |k, n| stale_progid.get(&(k.to_string(), n.to_string())).cloned(),
            |p| p == current
        ));

        // 3. Registered via Explorer OpenWith (Applications\Folio Flow.exe) to deleted folder -> must repair.
        let mut stale_app = HashMap::new();
        stale_app.insert(
            (
                r"Software\Classes\Applications\Folio Flow.exe\shell\open\command".to_string(),
                String::new(),
            ),
            format!("\"{old_deleted}\" \"%1\""),
        );
        assert!(needs_association_repair(
            current,
            |k, n| stale_app.get(&(k.to_string(), n.to_string())).cloned(),
            |p| p == current
        ));

        // 4. Complete up-to-date registration for current exe -> idempotent (no repair).
        let complete: HashMap<(String, String), String> = registration_entries(current)
            .into_iter()
            .map(|(k, n, v)| ((k, n), v))
            .collect();
        assert!(!needs_association_repair(
            current,
            |k, n| complete.get(&(k.to_string(), n.to_string())).cloned(),
            |p| p == current
        ));

        // 5. Same exe registered, but missing Applications\...\DefaultIcon (legacy 0.4.1-0.4.3 state) -> repair.
        let mut legacy = complete.clone();
        legacy.remove(&(
            r"Software\Classes\Applications\Folio Flow.exe\DefaultIcon".to_string(),
            String::new(),
        ));
        assert!(needs_association_repair(
            current,
            |k, n| legacy.get(&(k.to_string(), n.to_string())).cloned(),
            |p| p == current
        ));

        // 6. Another still-existing copy is registered -> do not hijack it.
        let other: HashMap<(String, String), String> = registration_entries(other_live)
            .into_iter()
            .map(|(k, n, v)| ((k, n), v))
            .collect();
        assert!(!needs_association_repair(
            current,
            |k, n| other.get(&(k.to_string(), n.to_string())).cloned(),
            |p| p == current || p == other_live
        ));
    }

    #[cfg(windows)]
    #[test]
    fn hkcu_registry_roundtrip_preserves_quotes_spaces_unicode_and_empty_values() {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
        use windows::core::PCWSTR;

        let subkey = format!(r"Software\FolioFlowUnitTest-{}", std::process::id());
        let expected_default = r#""C:\用户 目录\Folio Flow (1)\Folio Flow.exe" "%1""#;
        let expected_named = r#""C:\用户 目录\Folio Flow (1)\Folio Flow.exe",0"#;

        write_hkcu_string(&subkey, "", expected_default).expect("write default value");
        write_hkcu_string(&subkey, "Icon", expected_named).expect("write named value");
        write_hkcu_string(&subkey, ".pdf", "").expect("write empty value");

        assert_eq!(
            read_hkcu_string(&subkey, "").as_deref(),
            Some(expected_default)
        );
        assert_eq!(
            read_hkcu_string(&subkey, "Icon").as_deref(),
            Some(expected_named)
        );
        assert_eq!(read_hkcu_string(&subkey, ".pdf").as_deref(), Some(""));
        assert_eq!(read_hkcu_string(&subkey, "Missing"), None);

        let subkey_wide = encode_wide(&subkey);
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey_wide.as_ptr()));
        }
    }
}
