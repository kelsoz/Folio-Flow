//! Named print configurations. Deliberately independent of last-used device
//! preferences, source page ranges, open documents and private DEVMODE data.
use super::*;
use crate::engine::print::{
    Duplex, Orientation, PaperChoice,
    layout::{Appearance, Layout},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub printer: Option<String>,
    pub paper: Option<PaperChoice>,
    pub orientation: Orientation,
    pub duplex: Duplex,
    pub copies: u16,
    pub collate: bool,
    pub reverse: bool,
    pub layout: Layout,
    pub appearance: Appearance,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Presets {
    pub entries: Vec<Preset>,
    pub default: Option<String>,
}

impl Presets {
    pub fn get(&self, name: &str) -> Option<&Preset> {
        self.entries.iter().find(|p| p.name == name)
    }

    pub fn upsert(&mut self, mut preset: Preset, make_default: bool) {
        let name = preset.name.trim().to_owned();
        preset.name = name.clone();
        if make_default {
            self.default = Some(name.clone());
        } else if self.default.as_ref() == Some(&name) {
            self.default = None;
        }
        if let Some(old) = self.entries.iter_mut().find(|p| p.name == name) {
            *old = preset;
        } else {
            self.entries.push(preset);
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.entries.retain(|p| p.name != name);
        if self.default.as_deref() == Some(name) {
            self.default = None;
        }
    }

    fn read(path: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut presets: Presets = serde_json::from_slice(&bytes)?;
        for p in &mut presets.entries {
            p.copies = p.copies.clamp(1, 999);
            p.layout.columns = p.layout.columns.clamp(1, 10);
            p.layout.rows = p.layout.rows.clamp(1, 10);
            p.layout.percent = p.layout.percent.clamp(1, 1000);
            p.layout.poster_percent = p.layout.poster_percent.clamp(1, 1000);
            p.layout.overlap_mm = p.layout.overlap_mm.min(100);
            p.layout.first_sheet = 1;
            p.layout.last_sheet = None;
            p.appearance.image_dpi = p
                .appearance
                .image_dpi
                .filter(|dpi| matches!(dpi, 150 | 300 | 600));
        }
        Ok(presets)
    }

    pub fn load() -> io::Result<Self> {
        if cfg!(test) {
            return Ok(Self::default());
        }
        Self::read(&config_path("print-presets.json")?)
    }

    /// Read the latest collection before touching a single named preset, so
    /// another window's saved entries survive. Never replace malformed JSON.
    pub fn edit(&mut self, change: impl FnOnce(&mut Self)) -> io::Result<()> {
        if cfg!(test) {
            change(self);
            return Ok(());
        }
        self.edit_at(&config_path("print-presets.json")?, change)
    }

    fn edit_at(&mut self, path: &Path, change: impl FnOnce(&mut Self)) -> io::Result<()> {
        let mut current = Self::read(path)?;
        change(&mut current);
        write_json_file(path, &current)?;
        *self = current;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::print::layout::{Mode, Order};

    #[test]
    fn print_presets_round_trip_named_settings_default_and_delete_across_windows() {
        let dir = std::env::temp_dir().join(format!("folio-presets-{}", std::process::id()));
        let path = dir.join("print-presets.json");
        let mut a = Presets::default();
        let mut b = Presets::default();
        let preset = Preset {
            name: "讲义 · 六页".into(),
            printer: Some("Office".into()),
            paper: None,
            orientation: Orientation::Landscape,
            duplex: Duplex::ShortEdge,
            copies: 2,
            collate: false,
            reverse: true,
            layout: Layout {
                mode: Mode::Multiple,
                columns: 3,
                rows: 2,
                order: Order::DownReverse,
                border: true,
                ..Default::default()
            },
            appearance: Appearance {
                annotations: false,
                grayscale: true,
                save_ink: true,
                image_dpi: Some(600),
            },
        };
        a.edit_at(&path, |list| list.upsert(preset.clone(), true))
            .unwrap();
        assert_eq!(Presets::read(&path).unwrap(), a);
        b.edit_at(&path, |list| {
            list.upsert(
                Preset {
                    name: "海报".into(),
                    ..preset.clone()
                },
                false,
            )
        })
        .unwrap();
        a.edit_at(&path, |list| {
            list.upsert(
                Preset {
                    copies: 4,
                    ..preset.clone()
                },
                true,
            )
        })
        .unwrap();
        let reloaded = Presets::read(&path).unwrap();
        assert_eq!(reloaded.entries.len(), 2);
        assert_eq!(
            reloaded
                .get(reloaded.default.as_deref().unwrap())
                .unwrap()
                .copies,
            4
        );
        b.edit_at(&path, |list| list.remove(&preset.name)).unwrap();
        assert!(b.default.is_none() && b.entries.len() == 1);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("first_sheet") && !raw.contains("last_sheet"));
        std::fs::write(&path, "bad data").unwrap();
        assert!(b.edit_at(&path, |list| list.remove("海报")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "bad data");
        assert_eq!(b.entries.len(), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
