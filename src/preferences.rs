//! Per-user preferences, independent of the portable executable location.
use std::{io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::ui::dialog::ExportFormat;

const VALID_EXPORT_SCALES: [f32; 4] = [1.0, 1.5, 2.0, 3.0];
const VALID_EXPORT_QUALITIES: [u8; 3] = [60, 75, 90];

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
}
