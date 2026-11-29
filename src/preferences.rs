//! Per-user preferences, independent of the portable executable location.
use std::{io, path::PathBuf};

pub fn directory() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|root| root.join("Folio Flow"))
}

pub fn load_light() -> bool {
    directory()
        .map(|p| p.join("theme.txt"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|value| value.trim() == "light")
}

pub fn save_light(light: bool) -> io::Result<()> {
    let path = directory()
        .map(|p| p.join("theme.txt"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))?;
    write_theme(&path, light)
}

fn write_theme(path: &std::path::Path, light: bool) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, if light { "light\n" } else { "dark\n" })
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

#[cfg(test)]
mod tests {
    #[test]
    fn theme_survives_reopening_and_can_be_replaced() {
        let root = std::env::temp_dir().join(format!("folio-theme-{}", std::process::id()));
        let path = root.join("theme.txt");
        super::write_theme(&path, true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "light");
        super::write_theme(&path, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "dark");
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
}
