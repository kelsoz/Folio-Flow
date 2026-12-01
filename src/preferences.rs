//! Per-user preferences, independent of the portable executable location.
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::ui::dialog::ExportFormat;
use crate::ui::theme::ChromeStyle;

pub const MAX_RECENT_FILES: usize = 10;
const VALID_EXPORT_SCALES: [f32; 4] = [1.0, 1.5, 2.0, 3.0];
const VALID_EXPORT_QUALITIES: [u8; 3] = [60, 75, 90];

/// PDF page font rendering preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontRendering {
    /// Default grayscale anti-aliasing (fuller, smoother strokes).
    #[default]
    Full,
    /// LCD subpixel rendering (`FPDF_LCD_TEXT`, crisp Edge/Chrome-like strokes).
    Sharp,
}

/// Default mouse wheel action in the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WheelBehavior {
    /// Default: scroll the document; hold Ctrl/Cmd + wheel to zoom.
    #[default]
    Scroll,
    /// Zoom at the cursor by default; hold Ctrl/Cmd + wheel to scroll.
    Zoom,
}

/// UI highlight / accent color preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentStyle {
    /// Default neutral monochrome Folio Flow accent.
    #[default]
    Default,
    /// macOS translucent system blue (`#007AFF` light / `#0A84FF` dark).
    Blue,
}

/// Persisted hidden / advanced options toggled from About -> Hidden Options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenPreferences {
    /// Optional UI chrome override (`None` = platform default).
    pub chrome: Option<ChromeStyle>,
    pub font_rendering: FontRendering,
    pub wheel_behavior: WheelBehavior,
    pub accent: AccentStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportPreferences {
    pub format: ExportFormat,
    pub jpg_scale: f32,
    pub jpg_quality: u8,
    pub png_scale: f32,
}

impl Default for ExportPreferences {
    fn default() -> Self {
        Self {
            format: ExportFormat::Markdown,
            jpg_scale: 1.0,
            jpg_quality: 75,
            png_scale: 1.0,
        }
    }
}

impl ExportPreferences {
    pub fn scale_for(self, format: ExportFormat) -> f32 {
        match format {
            ExportFormat::Png => self.png_scale,
            ExportFormat::Jpg | ExportFormat::Markdown => self.jpg_scale,
        }
    }

    fn sanitized(mut self) -> Self {
        if !VALID_EXPORT_SCALES.contains(&self.jpg_scale) {
            self.jpg_scale = 1.0;
        }
        if !VALID_EXPORT_QUALITIES.contains(&self.jpg_quality) {
            self.jpg_quality = 75;
        }
        if !VALID_EXPORT_SCALES.contains(&self.png_scale) {
            self.png_scale = 1.0;
        }
        self
    }
}

pub fn directory() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|root| root.join("Folio Flow"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
    System,
}

impl ThemeMode {
    pub fn from_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "system" => Self::System,
            _ => Self::Dark,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }
}

pub fn load_theme() -> ThemeMode {
    directory()
        .map(|p| p.join("theme.txt"))
        .and_then(|path| read_theme(&path))
        .unwrap_or_default()
}

pub fn save_theme(mode: ThemeMode) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("theme.txt"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_theme(&path, mode)
}

fn read_theme(path: &std::path::Path) -> Option<ThemeMode> {
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| ThemeMode::from_code(&raw))
}

fn write_theme(path: &std::path::Path, mode: ThemeMode) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, format!("{}\n", mode.code()))
}

/// Queries the current OS app theme (`Some(true)` for light, `Some(false)` for
/// dark) without spawning threads or polling.
pub fn system_is_light() -> Option<bool> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
        use windows::core::w;

        let mut value: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `value` is a valid stack u32 matching `size` and `RRF_RT_REG_DWORD`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut value as *mut u32).cast::<c_void>()),
                Some(&mut size),
            )
        };
        if status.is_ok() {
            Some(value != 0)
        } else {
            None
        }
    }

    #[cfg(not(windows))]
    {
        None
    }
}

pub fn load_remember() -> bool {
    directory()
        .and_then(|p| std::fs::read_to_string(p.join("remember.txt")).ok())
        .is_none_or(|s| s.trim() != "off")
}
pub fn save_remember(remember: bool) -> io::Result<()> {
    let dir = directory().ok_or_else(|| io::Error::other("No user config directory"))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("remember.txt"),
        if remember { "on" } else { "off" },
    )
}

/// Whether double-clicking another document opens it as a tab in an existing
/// window (`true`, default) or in a new independent window (`false`).
pub fn load_open_in_tabs() -> bool {
    directory()
        .and_then(|p| std::fs::read_to_string(p.join("open-in-tabs.txt")).ok())
        .is_none_or(|s| s.trim() != "off")
}

pub fn save_open_in_tabs(open_in_tabs: bool) -> io::Result<()> {
    let dir = directory().ok_or_else(|| io::Error::other("No user config directory"))?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("open-in-tabs.txt"),
        if open_in_tabs { "on" } else { "off" },
    )
}

pub fn load_sidebar_width() -> Option<f32> {
    directory()
        .map(|p| p.join("sidebar-width.txt"))
        .and_then(|path| read_sidebar_width(&path))
}

pub fn save_sidebar_width(width: Option<f32>) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("sidebar-width.txt"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_sidebar_width(&path, width)
}

fn read_sidebar_width(path: &std::path::Path) -> Option<f32> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "default" {
        return None;
    }
    trimmed
        .parse::<f32>()
        .ok()
        .filter(|width| width.is_finite() && *width > 0.0)
}

fn write_sidebar_width(path: &std::path::Path, width: Option<f32>) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let content = match width.filter(|width| width.is_finite() && *width > 0.0) {
        Some(width) => format!("{width:.1}\n"),
        None => "default\n".to_string(),
    };
    std::fs::write(path, content)
}

pub fn load_language() -> Language {
    directory()
        .map(|p| p.join("language.txt"))
        .and_then(|path| read_language(&path))
        .unwrap_or(Language::Zh)
}

pub fn save_language(language: Language) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("language.txt"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_language(&path, language)
}

fn read_language(path: &std::path::Path) -> Option<Language> {
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| Language::from_code(&raw))
}

fn write_language(path: &std::path::Path, language: Language) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, format!("{}\n", language.code()))
}

pub fn load_export_preferences() -> ExportPreferences {
    directory()
        .map(|p| p.join("export.json"))
        .and_then(|path| read_export_preferences(&path))
        .unwrap_or_default()
}

pub fn save_export_preferences(prefs: ExportPreferences) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("export.json"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_export_preferences(&path, prefs)
}

fn read_export_preferences(path: &std::path::Path) -> Option<ExportPreferences> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<ExportPreferences>(&raw)
        .ok()
        .map(ExportPreferences::sanitized)
}

fn write_export_preferences(path: &std::path::Path, prefs: ExportPreferences) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let bytes = serde_json::to_vec_pretty(&prefs.sanitized())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, bytes)
}

pub fn load_hidden_preferences() -> HiddenPreferences {
    directory()
        .map(|p| p.join("hidden.json"))
        .and_then(|path| read_hidden_preferences(&path))
        .unwrap_or_default()
}

pub fn save_hidden_preferences(prefs: HiddenPreferences) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("hidden.json"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_hidden_preferences(&path, prefs)
}

fn read_hidden_preferences(path: &std::path::Path) -> Option<HiddenPreferences> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<HiddenPreferences>(&raw).ok()
}

fn write_hidden_preferences(path: &std::path::Path, prefs: HiddenPreferences) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let bytes = serde_json::to_vec_pretty(&prefs)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, bytes)
}

fn clean_recent_path(path: PathBuf) -> PathBuf {
    let resolved = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    };
    let raw = resolved.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(verbatim) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(verbatim)
    } else {
        resolved
    }
}

fn sanitize_recent_files(raw: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in raw {
        if path.as_os_str().is_empty() {
            continue;
        }
        let cleaned = clean_recent_path(path);
        let key = crate::instance::normalize_document_key(&cleaned);
        if out
            .iter()
            .any(|existing: &PathBuf| crate::instance::normalize_document_key(existing) == key)
        {
            continue;
        }
        out.push(cleaned);
        if out.len() >= MAX_RECENT_FILES {
            break;
        }
    }
    out
}

pub fn record_recent_file(paths: &mut Vec<PathBuf>, path: PathBuf) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let cleaned = clean_recent_path(path);
    let key = crate::instance::normalize_document_key(&cleaned);
    if paths
        .first()
        .is_some_and(|first| crate::instance::normalize_document_key(first) == key)
    {
        return false;
    }
    paths.retain(|existing| crate::instance::normalize_document_key(existing) != key);
    paths.insert(0, cleaned);
    paths.truncate(MAX_RECENT_FILES);
    true
}

pub fn remove_recent_file(paths: &mut Vec<PathBuf>, path: &Path) -> bool {
    let key = crate::instance::normalize_document_key(path);
    let before = paths.len();
    paths.retain(|existing| crate::instance::normalize_document_key(existing) != key);
    paths.len() != before
}

/// Builds concise menu labels for recent documents, appending the parent folder
/// name only when multiple entries share the same file name.
pub fn recent_display_labels(paths: &[PathBuf]) -> Vec<String> {
    let names: Vec<String> = paths
        .iter()
        .map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        })
        .collect();

    let mut counts: HashMap<String, usize> = HashMap::new();
    for name in &names {
        *counts.entry(name.to_lowercase()).or_insert(0) += 1;
    }

    paths
        .iter()
        .zip(names)
        .map(|(path, name)| {
            if counts.get(&name.to_lowercase()).copied().unwrap_or(0) > 1
                && let Some(parent) = path
                    .parent()
                    .and_then(Path::file_name)
                    .map(|p| p.to_string_lossy().into_owned())
                    .filter(|p| !p.is_empty())
            {
                format!("{name} ({parent})")
            } else {
                name
            }
        })
        .collect()
}

pub fn load_recent_files() -> Vec<PathBuf> {
    directory()
        .map(|p| p.join("recent.json"))
        .map(|path| read_recent_files(&path))
        .unwrap_or_default()
}

pub fn save_recent_files(paths: &[PathBuf]) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("recent.json"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_recent_files(&path, paths)
}

fn read_recent_files(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<PathBuf>>(&raw).ok())
        .map(sanitize_recent_files)
        .unwrap_or_default()
}

fn write_recent_files(path: &Path, paths: &[PathBuf]) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let cleaned = sanitize_recent_files(paths.to_vec());
    let bytes = serde_json::to_vec_pretty(&cleaned)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use crate::i18n::Language;
    use crate::ui::dialog::ExportFormat;

    #[test]
    fn theme_survives_reopening_and_can_be_replaced() {
        let root = std::env::temp_dir().join(format!("folio-theme-{}", std::process::id()));
        let path = root.join("theme.txt");
        super::write_theme(&path, super::ThemeMode::Light).unwrap();
        assert_eq!(super::read_theme(&path), Some(super::ThemeMode::Light));
        super::write_theme(&path, super::ThemeMode::System).unwrap();
        assert_eq!(super::read_theme(&path), Some(super::ThemeMode::System));
        super::write_theme(&path, super::ThemeMode::Dark).unwrap();
        assert_eq!(super::read_theme(&path), Some(super::ThemeMode::Dark));
        std::fs::write(&path, "unexpected\n").unwrap();
        assert_eq!(super::read_theme(&path), Some(super::ThemeMode::Dark));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sidebar_width_roundtrips_and_resets() {
        let root = std::env::temp_dir().join(format!("folio-sidebar-width-{}", std::process::id()));
        let path = root.join("sidebar-width.txt");
        super::write_sidebar_width(&path, Some(340.5)).unwrap();
        assert_eq!(super::read_sidebar_width(&path), Some(340.5));
        super::write_sidebar_width(&path, None).unwrap();
        assert_eq!(super::read_sidebar_width(&path), None);
        std::fs::write(&path, "NaN\n").unwrap();
        assert_eq!(super::read_sidebar_width(&path), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn language_roundtrips_and_defaults_safely() {
        let root = std::env::temp_dir().join(format!("folio-language-{}", std::process::id()));
        let path = root.join("language.txt");
        assert_eq!(super::read_language(&path), None);
        super::write_language(&path, Language::En).unwrap();
        assert_eq!(super::read_language(&path), Some(Language::En));
        super::write_language(&path, Language::Zh).unwrap();
        assert_eq!(super::read_language(&path), Some(Language::Zh));
        std::fs::write(&path, "unexpected\n").unwrap();
        assert_eq!(super::read_language(&path), Some(Language::Zh));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_preferences_roundtrip_and_sanitize_invalid_values() {
        let root = std::env::temp_dir().join(format!("folio-export-prefs-{}", std::process::id()));
        let path = root.join("export.json");
        assert_eq!(super::read_export_preferences(&path), None);

        let prefs = super::ExportPreferences {
            format: ExportFormat::Png,
            jpg_scale: 2.0,
            jpg_quality: 90,
            png_scale: 3.0,
        };
        super::write_export_preferences(&path, prefs).unwrap();
        assert_eq!(super::read_export_preferences(&path), Some(prefs));

        std::fs::write(
            &path,
            r#"{"format":"jpg","jpg_scale":9.0,"jpg_quality":42,"png_scale":-1.0}"#,
        )
        .unwrap();
        assert_eq!(
            super::read_export_preferences(&path),
            Some(super::ExportPreferences {
                format: ExportFormat::Jpg,
                jpg_scale: 1.0,
                jpg_quality: 75,
                png_scale: 1.0,
            })
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recent_files_deduplicate_cap_and_roundtrip() {
        let root = std::env::temp_dir().join(format!("folio-recent-{}", std::process::id()));
        let path = root.join("recent.json");
        assert!(super::read_recent_files(&path).is_empty());

        let mut list = Vec::new();
        for index in 0..(super::MAX_RECENT_FILES + 3) {
            let file = root.join(format!("doc-{index}.pdf"));
            assert!(super::record_recent_file(&mut list, file));
        }
        assert_eq!(list.len(), super::MAX_RECENT_FILES);
        assert_eq!(
            list[0],
            root.join(format!("doc-{}.pdf", super::MAX_RECENT_FILES + 2))
        );

        // Recording the already-most-recent file is a no-op; older files move to front.
        let newest = list[0].clone();
        assert!(!super::record_recent_file(&mut list, newest));
        let promoted = list[3].clone();
        assert!(super::record_recent_file(&mut list, promoted.clone()));
        assert_eq!(list[0], promoted);
        assert_eq!(list.len(), super::MAX_RECENT_FILES);

        super::write_recent_files(&path, &list).unwrap();
        assert_eq!(super::read_recent_files(&path), list);

        assert!(super::remove_recent_file(&mut list, &promoted));
        assert_eq!(list.len(), super::MAX_RECENT_FILES - 1);
        assert!(!super::remove_recent_file(&mut list, &promoted));

        std::fs::write(&path, "not valid json").unwrap();
        assert!(super::read_recent_files(&path).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recent_display_labels_disambiguate_duplicate_names() {
        let paths = vec![
            std::path::PathBuf::from("/work/alpha/report.pdf"),
            std::path::PathBuf::from("/work/beta/report.pdf"),
            std::path::PathBuf::from("/work/gamma/slides.pdf"),
        ];
        assert_eq!(
            super::recent_display_labels(&paths),
            vec![
                "report.pdf (alpha)".to_string(),
                "report.pdf (beta)".to_string(),
                "slides.pdf".to_string(),
            ]
        );
    }
}
