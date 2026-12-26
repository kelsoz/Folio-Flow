//! Per-user preferences, independent of the portable executable location.
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::i18n::Language;
use crate::ui::dialog::ExportFormat;
use crate::ui::theme::ChromeStyle;

#[cfg(windows)]
mod portable;
#[cfg(windows)]
pub mod print_presets;

/// Preferences currently live beside this executable (Windows only).
pub fn portable_mode_active() -> bool {
    #[cfg(windows)]
    {
        portable::active()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The requested mode, including a transition pending until the next restart.
pub fn portable_mode_requested() -> bool {
    #[cfg(windows)]
    {
        portable::requested()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Select the mode for the next launch; this process keeps its current profile.
pub fn request_portable_mode(enabled: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        portable::request(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Portable mode is Windows-only",
        ))
    }
}

pub const MAX_RECENT_FILES: usize = 10;
/// Pinned welcome documents sit outside the recent cap. A further pin releases
/// the oldest pin back into the recent list instead of deleting it.
pub const MAX_PINNED_FILES: usize = 24;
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

/// What a left click does in the single-page and double-page reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeftButtonHabit {
    /// Drag selects text. Hold Space to pan with the left button instead.
    #[default]
    Select,
    /// Drag pans. A click on text or a link still selects and follows it.
    Pan,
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

/// Whether a plain mouse wheel should zoom.
///
/// Single-page documents follow `single_page`. Every other document, including
/// multi-page PDFs, follows `document` and ignores the single-page habit.
pub fn wheel_zooms_by_default(
    page_count: u32,
    single_page: WheelBehavior,
    document: WheelBehavior,
) -> bool {
    let behavior = if page_count == 1 {
        single_page
    } else {
        document
    };
    behavior == WheelBehavior::Zoom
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

/// Default initial window size when no previous window geometry is saved.
pub const DEFAULT_WINDOW_WIDTH: f32 = 1360.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 870.0;
const MIN_SAVED_WINDOW_WIDTH: f32 = 560.0;
const MIN_SAVED_WINDOW_HEIGHT: f32 = 380.0;
const MAX_SAVED_WINDOW_WIDTH: f32 = 3840.0;
const MAX_SAVED_WINDOW_HEIGHT: f32 = 2400.0;
/// Windows parks a minimized window at -32000 physical pixels. At 300% scale
/// that is still about -10667 logical pixels, far past any real monitor.
const ICONIC_COORDINATE: f32 = -10_000.0;

/// Windows writes this kind of origin while the window is minimized.
pub(crate) fn position_is_iconic(x: f32, y: f32) -> bool {
    x <= ICONIC_COORDINATE || y <= ICONIC_COORDINATE
}

/// Persisted window restore size and maximized state (OS handles window position).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPreferences {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

impl Default for WindowPreferences {
    fn default() -> Self {
        Self {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            maximized: false,
            x: None,
            y: None,
        }
    }
}

impl WindowPreferences {
    pub fn sanitized(mut self) -> Self {
        if !self.width.is_finite() {
            self.width = DEFAULT_WINDOW_WIDTH;
        }
        if !self.height.is_finite() {
            self.height = DEFAULT_WINDOW_HEIGHT;
        }
        self.width = self
            .width
            .round()
            .clamp(MIN_SAVED_WINDOW_WIDTH, MAX_SAVED_WINDOW_WIDTH);
        self.height = self
            .height
            .round()
            .clamp(MIN_SAVED_WINDOW_HEIGHT, MAX_SAVED_WINDOW_HEIGHT);
        if !matches!((self.x, self.y), (Some(x), Some(y)) if x.is_finite() && y.is_finite()) {
            self.x = None;
            self.y = None;
        }
        if let (Some(x), Some(y)) = (self.x, self.y)
            && position_is_iconic(x, y)
        {
            self.x = None;
            self.y = None;
            self.width = DEFAULT_WINDOW_WIDTH;
            self.height = DEFAULT_WINDOW_HEIGHT;
            self.maximized = false;
        }
        self
    }
}

/// Persisted hidden / advanced options toggled from About -> Hidden Options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenPreferences {
    /// Optional UI chrome override (`None` = platform default).
    pub chrome: Option<ChromeStyle>,
    pub font_rendering: FontRendering,
    pub wheel_behavior: WheelBehavior,
    pub accent: AccentStyle,
    /// Windows DX12 DirectComposition path that avoids VRR flicker.
    /// Applied at process start; changing it requires a restart.
    pub vrr_compat: bool,
    /// Permit 12800% manual magnification instead of the usual 800%.
    pub high_zoom: bool,
    /// Continue scrolling briefly after releasing wheel/trackpad input.
    pub scroll_inertia: bool,
    /// Use a dark page palette only when the app is dark.
    pub page_night_mode: bool,
}

impl Default for HiddenPreferences {
    fn default() -> Self {
        Self {
            chrome: None,
            font_rendering: FontRendering::default(),
            wheel_behavior: WheelBehavior::default(),
            accent: AccentStyle::default(),
            vrr_compat: false,
            high_zoom: false,
            scroll_inertia: true,
            page_night_mode: false,
        }
    }
}

/// Whether this process should present through a transparent DirectComposition
/// swapchain. `WGPU_DX12_PRESENTATION_SYSTEM` wins when it names Visual or Hwnd.
/// Latch the selected window presentation path for the whole process. A
/// preference change must not make newly opened windows disagree with the
/// already-running compositor until the user restarts the app.
static WINDOWS_DIRECT_COMPOSITION: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn windows_direct_composition() -> bool {
    cfg!(windows)
        && *WINDOWS_DIRECT_COMPOSITION
            .get_or_init(|| select_direct_composition(load_hidden_preferences().vrr_compat))
}

/// Resolve the active startup preference without another preferences read.
pub(crate) fn windows_direct_composition_for(vrr_compat: bool) -> bool {
    cfg!(windows)
        && *WINDOWS_DIRECT_COMPOSITION.get_or_init(|| select_direct_composition(vrr_compat))
}

/// The window transparency policy must agree with the selected GPU backend.
fn select_direct_composition(vrr_compat: bool) -> bool {
    if std::env::var("WGPU_BACKEND").is_ok_and(|value| {
        !value
            .to_ascii_lowercase()
            .split(',')
            .any(|name| matches!(name.trim(), "dx12" | "d3d12"))
    }) || std::env::var("ICED_BACKEND").is_ok_and(|value| {
        let mut names = value.split(',').filter(|name| !name.is_empty()).peekable();
        names.peek().is_some() && names.all(|name| name == "tiny-skia")
    }) {
        return false;
    }
    match std::env::var("WGPU_DX12_PRESENTATION_SYSTEM") {
        Ok(value) => match value.to_ascii_lowercase().as_str() {
            "dxgifromvisual" | "visual" => true,
            "dxgifromhwnd" | "hwnd" => false,
            _ => vrr_compat,
        },
        Err(_) => vrr_compat,
    }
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
            ExportFormat::Jpg | ExportFormat::Markdown | ExportFormat::Pdf => self.jpg_scale,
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

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintPreferences {
    /// Last printer used, when it is still installed.
    pub printer: Option<String>,
    pub orientation: crate::engine::print::Orientation,
    pub duplex: crate::engine::print::Duplex,
    pub copies: u16,
}

#[cfg(windows)]
impl Default for PrintPreferences {
    fn default() -> Self {
        Self {
            printer: None,
            orientation: crate::engine::print::Orientation::Auto,
            duplex: crate::engine::print::Duplex::Simplex,
            copies: 1,
        }
    }
}

#[cfg(windows)]
impl PrintPreferences {
    fn sanitized(mut self) -> Self {
        self.copies = self.copies.clamp(1, 999);
        self
    }
}

pub fn directory() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        portable::directory()
    }
    #[cfg(not(windows))]
    {
        default_directory()
    }
}

fn default_directory() -> Option<PathBuf> {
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

fn config_path(file: &str) -> io::Result<PathBuf> {
    directory()
        .map(|dir| dir.join(file))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))
}

/// Atomically writes `bytes` to `path` via a sibling temporary file + rename,
/// ensuring parent directories exist and never leaving a half-written config file.
fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp.{}",
        path.extension().and_then(|e| e.to_str()).unwrap_or("cfg"),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, bytes)
        }
    }
}

fn read_bool_flag(file: &str, default_on: bool) -> bool {
    let Some(raw) = directory().and_then(|dir| std::fs::read_to_string(dir.join(file)).ok()) else {
        return default_on;
    };
    raw.trim() != "off"
}

fn write_bool_flag(file: &str, value: bool) -> io::Result<()> {
    let path = config_path(file)?;
    write_bytes_atomic(&path, if value { b"on" } else { b"off" })
}

fn read_json_file<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<T>(&raw).ok()
}

fn write_json_file<T: Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_bytes_atomic(path, &bytes)
}

pub fn load_theme() -> ThemeMode {
    config_path("theme.txt")
        .ok()
        .and_then(|path| read_theme(&path))
        .unwrap_or_default()
}

pub fn save_theme(mode: ThemeMode) -> io::Result<()> {
    write_theme(&config_path("theme.txt")?, mode)
}

fn read_theme(path: &Path) -> Option<ThemeMode> {
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| ThemeMode::from_code(&raw))
}

fn write_theme(path: &Path, mode: ThemeMode) -> io::Result<()> {
    write_bytes_atomic(path, format!("{}\n", mode.code()).as_bytes())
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

/// Defaults explicitly chosen via Alt-click. Missing fields preserve the
/// existing opening behaviour, and old configurations remain compatible.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingDefaults {
    pub sidebar_open: Option<bool>,
    pub layout: Option<DefaultLayout>,
    pub zoom: Option<DefaultZoom>,
    pub organizer_track: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultLayout {
    Single,
    Double,
    Organizer,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultZoom {
    FitWidth,
    FitPage,
    Manual(f32),
}

impl ReadingDefaults {
    fn sanitized(mut self) -> Self {
        if let Some(DefaultZoom::Manual(value)) = self.zoom {
            self.zoom = value.is_finite().then(|| {
                DefaultZoom::Manual(value.clamp(
                    crate::ui::viewer::MIN_ZOOM,
                    crate::ui::viewer::EXTENDED_MAX_ZOOM,
                ))
            });
        }
        self.organizer_track = self.organizer_track.filter(|v| v.is_finite()).map(|v| {
            v.clamp(
                crate::ui::organizer::MIN_TRACK,
                crate::ui::organizer::MAX_TRACK,
            )
        });
        self
    }
}

pub fn load_reading_defaults() -> ReadingDefaults {
    config_path("reading-defaults.json")
        .ok()
        .and_then(|path| read_json_file::<ReadingDefaults>(&path))
        .unwrap_or_default()
        .sanitized()
}

pub fn save_reading_defaults(defaults: ReadingDefaults) -> io::Result<()> {
    write_json_file(
        &config_path("reading-defaults.json")?,
        &defaults.sanitized(),
    )
}

pub fn load_remember() -> bool {
    read_bool_flag("remember.txt", true)
}

pub fn save_remember(remember: bool) -> io::Result<()> {
    write_bool_flag("remember.txt", remember)
}

/// Whether double-clicking another document opens it as a tab in an existing
/// window (`true`, default) or in a new independent window (`false`).
pub fn load_open_in_tabs() -> bool {
    read_bool_flag("open-in-tabs.txt", true)
}

pub fn save_open_in_tabs(open_in_tabs: bool) -> io::Result<()> {
    write_bool_flag("open-in-tabs.txt", open_in_tabs)
}

/// Wheel habit for a one-page document. Multi-page documents ignore this.
pub fn load_single_page_wheel() -> WheelBehavior {
    let Some(raw) =
        directory().and_then(|dir| std::fs::read_to_string(dir.join("single-page-wheel.txt")).ok())
    else {
        return WheelBehavior::Scroll;
    };
    match raw.trim() {
        "zoom" => WheelBehavior::Zoom,
        _ => WheelBehavior::Scroll,
    }
}

pub fn load_left_button() -> LeftButtonHabit {
    let Some(raw) =
        directory().and_then(|dir| std::fs::read_to_string(dir.join("left-button.txt")).ok())
    else {
        return LeftButtonHabit::Select;
    };
    match raw.trim() {
        "pan" => LeftButtonHabit::Pan,
        _ => LeftButtonHabit::Select,
    }
}

pub fn save_left_button(habit: LeftButtonHabit) -> io::Result<()> {
    let code = match habit {
        LeftButtonHabit::Select => "select",
        LeftButtonHabit::Pan => "pan",
    };
    write_bytes_atomic(
        &config_path("left-button.txt")?,
        format!("{code}\n").as_bytes(),
    )
}

pub fn save_single_page_wheel(behavior: WheelBehavior) -> io::Result<()> {
    let code = match behavior {
        WheelBehavior::Scroll => "scroll",
        WheelBehavior::Zoom => "zoom",
    };
    write_bytes_atomic(
        &config_path("single-page-wheel.txt")?,
        format!("{code}\n").as_bytes(),
    )
}

pub fn load_window_preferences() -> WindowPreferences {
    let Some(raw) =
        directory().and_then(|dir| std::fs::read_to_string(dir.join("window.json")).ok())
    else {
        return WindowPreferences::default();
    };
    serde_json::from_str::<WindowPreferences>(&raw)
        .map(WindowPreferences::sanitized)
        .unwrap_or_default()
}

pub fn save_window_preferences(prefs: WindowPreferences) -> io::Result<()> {
    let path = config_path("window.json")?;
    let json = serde_json::to_vec(&prefs.sanitized())
        .map_err(|error| io::Error::other(error.to_string()))?;
    write_bytes_atomic(&path, &json)
}

pub fn load_sidebar_width() -> Option<f32> {
    config_path("sidebar-width.txt")
        .ok()
        .and_then(|path| read_sidebar_width(&path))
}

pub fn save_sidebar_width(width: Option<f32>) -> io::Result<()> {
    write_sidebar_width(&config_path("sidebar-width.txt")?, width)
}

fn read_sidebar_width(path: &Path) -> Option<f32> {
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

fn write_sidebar_width(path: &Path, width: Option<f32>) -> io::Result<()> {
    let content = match width.filter(|width| width.is_finite() && *width > 0.0) {
        Some(width) => format!("{width:.1}\n"),
        None => "default\n".to_string(),
    };
    write_bytes_atomic(path, content.as_bytes())
}

/// Maps a BCP-47 / POSIX locale tag (e.g. `zh-CN`, `zh-Hans`, `zh_TW.UTF-8`,
/// `en-US`, `ja-JP`) to the app's supported UI language: Chinese for any `zh`
/// locale, English for everything else.
#[cfg_attr(windows, allow(dead_code))]
fn language_from_locale(locale: &str) -> Language {
    let primary = locale
        .trim()
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if primary == "zh" || primary == "chinese" {
        Language::Zh
    } else {
        Language::En
    }
}

/// Queries the active OS display language for first-run initialization.
fn system_language() -> Language {
    #[cfg(windows)]
    {
        // Win32 `GetUserDefaultUILanguage` returns the active Windows UI LANGID.
        // Primary language ID `0x04` (`LANG_CHINESE`) covers all Chinese variants
        // (zh-CN, zh-TW, zh-HK, zh-SG, zh-MO, zh-Hans, zh-Hant).
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        const LANG_CHINESE: u16 = 0x04;
        // SAFETY: `GetUserDefaultUILanguage` takes no pointers and is always safe to call.
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        if (lang_id & 0x03FF) == LANG_CHINESE {
            Language::Zh
        } else {
            Language::En
        }
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, c_char};

        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};

        if let Some(cls) = AnyClass::get(c"NSLocale") {
            // SAFETY: `preferredLanguages` returns an `NSArray<NSString *>` of BCP-47 tags.
            unsafe {
                let langs: *mut AnyObject = msg_send![cls, preferredLanguages];
                if !langs.is_null() {
                    let count: usize = msg_send![langs, count];
                    if count > 0 {
                        let first: *mut AnyObject = msg_send![langs, objectAtIndex: 0usize];
                        if !first.is_null() {
                            let utf8: *const c_char = msg_send![first, UTF8String];
                            if !utf8.is_null() {
                                return language_from_locale(
                                    &CStr::from_ptr(utf8).to_string_lossy(),
                                );
                            }
                        }
                    }
                }
            }
        }
        Language::En
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(key)
                && !value.trim().is_empty()
            {
                return language_from_locale(&value);
            }
        }
        Language::En
    }
}

/// Loads the persisted language preference; on first run (when `language.txt`
/// does not exist yet), detects the OS display language once and saves it so
/// subsequent OS language changes never override the user's app language.
fn load_or_init_language_at(path: &Path, detect: impl FnOnce() -> Language) -> Language {
    if let Some(saved) = read_language(path) {
        return saved;
    }
    let detected = detect();
    let _ = write_language(path, detected);
    detected
}

pub fn load_language() -> Language {
    config_path("language.txt")
        .map(|path| load_or_init_language_at(&path, system_language))
        .unwrap_or_else(|_| system_language())
}

pub fn save_language(language: Language) -> io::Result<()> {
    write_language(&config_path("language.txt")?, language)
}

fn read_language(path: &Path) -> Option<Language> {
    std::fs::read_to_string(path)
        .ok()
        .map(|raw| Language::from_code(&raw))
}

fn write_language(path: &Path, language: Language) -> io::Result<()> {
    write_bytes_atomic(path, format!("{}\n", language.code()).as_bytes())
}

pub fn load_export_preferences() -> ExportPreferences {
    config_path("export.json")
        .ok()
        .and_then(|path| read_export_preferences(&path))
        .unwrap_or_default()
}

pub fn save_export_preferences(prefs: ExportPreferences) -> io::Result<()> {
    write_export_preferences(&config_path("export.json")?, prefs)
}

fn read_export_preferences(path: &Path) -> Option<ExportPreferences> {
    read_json_file::<ExportPreferences>(path).map(ExportPreferences::sanitized)
}

fn write_export_preferences(path: &Path, prefs: ExportPreferences) -> io::Result<()> {
    write_json_file(path, &prefs.sanitized())
}

#[cfg(windows)]
pub fn load_print_preferences() -> PrintPreferences {
    config_path("print.json")
        .ok()
        .and_then(|path| read_json_file::<PrintPreferences>(&path))
        .map(PrintPreferences::sanitized)
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn save_print_preferences(prefs: PrintPreferences) -> io::Result<()> {
    write_json_file(&config_path("print.json")?, &prefs.sanitized())
}

pub fn load_hidden_preferences() -> HiddenPreferences {
    config_path("hidden.json")
        .ok()
        .and_then(|path| read_hidden_preferences(&path))
        .unwrap_or_default()
}

pub fn save_hidden_preferences(prefs: HiddenPreferences) -> io::Result<()> {
    write_hidden_preferences(&config_path("hidden.json")?, prefs)
}

fn read_hidden_preferences(path: &Path) -> Option<HiddenPreferences> {
    read_json_file(path)
}

fn write_hidden_preferences(path: &Path, prefs: HiddenPreferences) -> io::Result<()> {
    write_json_file(path, &prefs)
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
    sanitize_path_list(raw, MAX_RECENT_FILES)
}

fn sanitize_path_list(raw: Vec<PathBuf>, limit: usize) -> Vec<PathBuf> {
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
        if out.len() >= limit {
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

fn same_recent_path(left: &Path, right: &Path) -> bool {
    crate::instance::normalize_document_key(left) == crate::instance::normalize_document_key(right)
}

/// Drops recent entries that are already pinned so a document is listed once.
pub fn drop_pinned_from_recent(recent: &mut Vec<PathBuf>, pinned: &[PathBuf]) {
    recent.retain(|path| !pinned.iter().any(|pin| same_recent_path(pin, path)));
}

/// Moves `path` to the front of `pinned` and out of `recent`.
///
/// When the pin list is already full, the oldest pin returns to the front of
/// the recent list.
pub fn pin_recent_file(
    recent: &mut Vec<PathBuf>,
    pinned: &mut Vec<PathBuf>,
    path: PathBuf,
) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let cleaned = clean_recent_path(path);
    let already = pinned.iter().any(|pin| same_recent_path(pin, &cleaned));
    drop_pinned_from_recent(recent, std::slice::from_ref(&cleaned));
    if already {
        return false;
    }
    pinned.retain(|pin| !same_recent_path(pin, &cleaned));
    pinned.insert(0, cleaned);
    while pinned.len() > MAX_PINNED_FILES {
        if let Some(oldest) = pinned.pop() {
            record_recent_file(recent, oldest);
        }
    }
    true
}

/// Returns a pinned document to the front of the recent list.
pub fn unpin_recent_file(
    recent: &mut Vec<PathBuf>,
    pinned: &mut Vec<PathBuf>,
    path: &Path,
) -> bool {
    let Some(index) = pinned.iter().position(|pin| same_recent_path(pin, path)) else {
        return false;
    };
    let removed = pinned.remove(index);
    record_recent_file(recent, removed);
    true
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

const MAX_QUIT_TABS: usize = 32;

pub fn load_quit_tabs() -> Vec<PathBuf> {
    config_path("quit-tabs.json")
        .ok()
        .and_then(|path| read_json_file::<Vec<PathBuf>>(&path))
        .map(|paths| sanitize_path_list(paths, MAX_QUIT_TABS))
        .unwrap_or_default()
}

pub fn save_quit_tabs(paths: &[PathBuf]) -> io::Result<()> {
    write_json_file(
        &config_path("quit-tabs.json")?,
        &sanitize_path_list(paths.to_vec(), MAX_QUIT_TABS),
    )
}

pub fn load_recent_files() -> Vec<PathBuf> {
    config_path("recent.json")
        .ok()
        .map(|path| read_recent_files(&path))
        .unwrap_or_default()
}

pub fn save_recent_files(paths: &[PathBuf]) -> io::Result<()> {
    write_recent_files(&config_path("recent.json")?, paths)
}

pub fn load_pinned_files() -> Vec<PathBuf> {
    config_path("pinned.json")
        .ok()
        .map(|path| read_pinned_files(&path))
        .unwrap_or_default()
}

pub fn save_pinned_files(paths: &[PathBuf]) -> io::Result<()> {
    write_pinned_files(&config_path("pinned.json")?, paths)
}

fn read_pinned_files(path: &Path) -> Vec<PathBuf> {
    read_json_file::<Vec<PathBuf>>(path)
        .map(|paths| sanitize_path_list(paths, MAX_PINNED_FILES))
        .unwrap_or_default()
}

fn write_pinned_files(path: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let cleaned = sanitize_path_list(paths.to_vec(), MAX_PINNED_FILES);
    write_json_file(path, &cleaned)
}

fn read_recent_files(path: &Path) -> Vec<PathBuf> {
    read_json_file::<Vec<PathBuf>>(path)
        .map(sanitize_recent_files)
        .unwrap_or_default()
}

fn write_recent_files(path: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let cleaned = sanitize_recent_files(paths.to_vec());
    write_json_file(path, &cleaned)
}

#[cfg(test)]
mod tests {
    use crate::i18n::Language;
    use crate::ui::dialog::ExportFormat;

    #[test]
    fn hidden_preferences_keep_optional_features_at_compatible_defaults() {
        let root = std::env::temp_dir().join(format!(
            "folio-hidden-vrr-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hidden.json");
        std::fs::write(&path, r#"{"font_rendering":"sharp"}"#).unwrap();
        let loaded = super::read_hidden_preferences(&path).unwrap();
        assert_eq!(loaded.font_rendering, super::FontRendering::Sharp);
        assert!(!loaded.vrr_compat);
        assert!(!loaded.high_zoom);
        assert!(loaded.scroll_inertia);
        assert!(!loaded.page_night_mode);
        assert!(!super::HiddenPreferences::default().vrr_compat);

        let mut prefs = loaded;
        prefs.vrr_compat = true;
        prefs.high_zoom = true;
        prefs.scroll_inertia = false;
        prefs.page_night_mode = true;
        super::write_hidden_preferences(&path, prefs).unwrap();
        assert_eq!(super::read_hidden_preferences(&path).unwrap(), prefs);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn windows_direct_composition_is_windows_only() {
        if cfg!(windows) {
            return;
        }
        assert!(!super::windows_direct_composition());
    }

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
    fn locale_tag_maps_chinese_to_zh_and_others_to_en() {
        for zh in ["zh", "zh-CN", "zh-Hans", "zh-TW", "zh_HK.UTF-8", "ZH-SG"] {
            assert_eq!(super::language_from_locale(zh), Language::Zh, "{zh}");
        }
        for other in ["en", "en-US", "ja-JP", "de-DE", "fr_FR.UTF-8", ""] {
            assert_eq!(super::language_from_locale(other), Language::En, "{other}");
        }
    }

    #[test]
    fn first_run_language_detects_once_and_persists() {
        let root =
            std::env::temp_dir().join(format!("folio-language-first-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("language.txt");

        // First run on a non-Chinese OS selects English and persists it.
        assert_eq!(
            super::load_or_init_language_at(&path, || Language::En),
            Language::En
        );
        assert_eq!(super::read_language(&path), Some(Language::En));

        // Subsequent runs ignore OS language changes (detector is never even called).
        assert_eq!(
            super::load_or_init_language_at(&path, || {
                panic!("OS language must not be queried after first run")
            }),
            Language::En
        );

        let _ = std::fs::remove_dir_all(&root);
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
    fn quit_tabs_roundtrip_keeps_order_and_drops_duplicates() {
        let root = std::env::temp_dir().join(format!("folio-quit-tabs-{}", std::process::id()));
        let path = root.join("quit-tabs.json");
        let first = root.join("a.pdf");
        let second = root.join("b.pdf");
        super::write_json_file(&path, &vec![first.clone(), second.clone(), first.clone()]).unwrap();
        let loaded = super::read_json_file::<Vec<std::path::PathBuf>>(&path).unwrap();
        assert_eq!(
            super::sanitize_path_list(loaded, super::MAX_QUIT_TABS),
            vec![first, second]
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

        let pinned_path = root.join("keep.pdf");
        let mut pinned = Vec::new();
        assert!(super::pin_recent_file(
            &mut list,
            &mut pinned,
            pinned_path.clone()
        ));
        assert_eq!(pinned, vec![pinned_path.clone()]);
        assert!(!list.iter().any(|path| path == &pinned_path));
        assert!(!super::pin_recent_file(
            &mut list,
            &mut pinned,
            pinned_path.clone()
        ));
        for index in 0..super::MAX_RECENT_FILES {
            super::record_recent_file(&mut list, root.join(format!("fresh-{index}.pdf")));
        }
        assert_eq!(pinned, vec![pinned_path.clone()]);
        assert_eq!(list.len(), super::MAX_RECENT_FILES);
        assert!(super::unpin_recent_file(
            &mut list,
            &mut pinned,
            &pinned_path
        ));
        assert!(pinned.is_empty());
        assert_eq!(list[0], pinned_path);
        let pinned_file = root.join("pinned.json");
        super::write_pinned_files(&pinned_file, &list).unwrap();
        assert_eq!(
            super::read_pinned_files(&pinned_file).len(),
            list.len().min(super::MAX_PINNED_FILES)
        );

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

    #[test]
    fn window_preferences_sanitize_and_roundtrip() {
        let defaults = super::WindowPreferences::default();
        let bad = super::WindowPreferences {
            width: f32::NAN,
            height: f32::INFINITY,
            maximized: true,
            x: Some(f32::NAN),
            y: Some(100.0),
        }
        .sanitized();
        assert_eq!(bad.width, defaults.width);
        assert_eq!(bad.height, defaults.height);
        assert!(bad.maximized);
        assert_eq!(bad.x, None);
        assert_eq!(bad.y, None);

        let iconic = super::WindowPreferences {
            width: 560.0,
            height: 380.0,
            maximized: false,
            x: Some(-21333.334),
            y: Some(-21333.334),
        }
        .sanitized();
        assert_eq!(iconic.width, defaults.width);
        assert_eq!(iconic.height, defaults.height);
        assert!(!iconic.maximized);
        assert_eq!(iconic.x, None);
        assert_eq!(iconic.y, None);

        let tiny = super::WindowPreferences {
            width: 100.0,
            height: 80.0,
            maximized: false,
            x: None,
            y: None,
        }
        .sanitized();
        assert_eq!(tiny.width, super::MIN_SAVED_WINDOW_WIDTH);
        assert_eq!(tiny.height, super::MIN_SAVED_WINDOW_HEIGHT);

        let root = std::env::temp_dir().join(format!("folio-window-prefs-{}", std::process::id()));
        let path = root.join("window.json");
        let saved = super::WindowPreferences {
            width: 1440.0,
            height: 920.0,
            maximized: true,
            x: Some(120.0),
            y: Some(80.0),
        };
        super::write_json_file(&path, &saved).unwrap();
        let loaded = super::read_json_file::<super::WindowPreferences>(&path)
            .map(super::WindowPreferences::sanitized)
            .unwrap();
        assert_eq!(loaded, saved);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn single_page_wheel_does_not_change_multi_page_documents() {
        use super::WheelBehavior;
        assert!(!super::wheel_zooms_by_default(
            3,
            WheelBehavior::Zoom,
            WheelBehavior::Scroll
        ));
        assert!(super::wheel_zooms_by_default(
            3,
            WheelBehavior::Scroll,
            WheelBehavior::Zoom
        ));
        assert!(super::wheel_zooms_by_default(
            1,
            WheelBehavior::Zoom,
            WheelBehavior::Scroll
        ));
        assert!(!super::wheel_zooms_by_default(
            1,
            WheelBehavior::Scroll,
            WheelBehavior::Zoom
        ));
        assert!(!super::wheel_zooms_by_default(
            0,
            WheelBehavior::Zoom,
            WheelBehavior::Scroll
        ));
    }
}

#[cfg(test)]
#[test]
fn reading_defaults_serialization_and_sanitization() {
    let defaults = ReadingDefaults {
        sidebar_open: Some(false),
        layout: Some(DefaultLayout::Double),
        zoom: Some(DefaultZoom::Manual(1.42)),
        organizer_track: Some(240.0),
    };
    assert_eq!(
        serde_json::from_str::<ReadingDefaults>("{}").unwrap(),
        ReadingDefaults::default()
    );
    assert_eq!(
        serde_json::from_slice::<ReadingDefaults>(&serde_json::to_vec(&defaults).unwrap()).unwrap(),
        defaults
    );
    let invalid = ReadingDefaults {
        zoom: Some(DefaultZoom::Manual(f32::NAN)),
        organizer_track: Some(1e9),
        ..ReadingDefaults::default()
    }
    .sanitized();
    assert_eq!(invalid.zoom, None);
    assert_eq!(
        invalid.organizer_track,
        Some(crate::ui::organizer::MAX_TRACK)
    );
}
