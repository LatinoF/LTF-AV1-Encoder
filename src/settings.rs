//! Saved settings of the app.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Whether the app lives on in the notification area without its window.
pub const TRAY: bool = false;

/// CRF values to choose from, the best quality first.
pub const CRF_VALUES: [u8; 8] = [16, 18, 20, 22, 24, 26, 28, 30];
const DEFAULT_CRF: u8 = 18;
const DEFAULT_PRESET: u8 = 6;

/// Accent colors ordered by hue, same set as the other LTF apps.
pub const ACCENT_PRESETS: [(&str, &str); 12] = [
    ("Red", "#EF4444"),
    ("Orange", "#F97316"),
    ("Amber", "#F59E0B"),
    ("Lime", "#84CC16"),
    ("Green", "#22C55E"),
    ("Emerald", "#10B981"),
    ("Teal", "#14B8A6"),
    ("Cyan", "#06B6D4"),
    ("Blue", "#3B82F6"),
    ("Indigo", "#6366F1"),
    ("Violet", "#8B5CF6"),
    ("Pink", "#EC4899"),
];

/// Missing values get their default, so a new version can add settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Search the CRF of each file.
    pub auto_crf: bool,
    /// The chosen CRF; with the search, the one for files without a result.
    pub crf: u8,
    pub preset: u8,
    /// Keep only Italian, English, and Japanese audio and subtitles.
    pub filter_tracks: bool,
    /// Also keep those without a language.
    pub keep_undetermined: bool,
    pub keep_images: bool,
    /// Compare each result with its source.
    pub vmaf: bool,
    /// Write a report after each run.
    pub report: bool,
    /// Whether the search can be chosen.
    pub show_auto_crf: bool,
    /// Values that cannot be chosen.
    pub hidden_crf: Vec<u8>,
    pub hidden_presets: Vec<u8>,
    /// Only when Windows starts the app.
    pub start_minimized: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    /// Look for a new version when the app starts.
    pub check_updates: bool,
    /// Install it without asking.
    pub auto_update: bool,
    pub theme: String,
    pub accent_color: String,
    /// Icon library.
    pub icon_pack: String,
    /// "filled" or "outline".
    pub icon_type: String,
    pub font: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_crf: false,
            crf: DEFAULT_CRF,
            preset: DEFAULT_PRESET,
            filter_tracks: false,
            keep_undetermined: true,
            keep_images: true,
            vmaf: false,
            report: true,
            show_auto_crf: true,
            hidden_crf: Vec::new(),
            hidden_presets: Vec::new(),
            start_minimized: true,
            minimize_to_tray: true,
            close_to_tray: true,
            check_updates: true,
            auto_update: false,
            theme: "dark".into(),
            accent_color: "#2878D8".into(),
            icon_pack: "tabler".into(),
            icon_type: "filled".into(),
            font: crate::fonts::DEFAULT.into(),
        }
    }
}

/// All values but the hidden ones; all of them if none would be left.
fn visible(all: impl Iterator<Item = u8> + Clone, hidden: &[u8]) -> Vec<u8> {
    let shown: Vec<u8> = all.clone().filter(|value| !hidden.contains(value)).collect();
    if shown.is_empty() { all.collect() } else { shown }
}

/// The value itself or the nearest one there is, the lower of two.
fn nearest(value: u8, values: &[u8]) -> u8 {
    values.iter().copied().min_by_key(|other| (other.abs_diff(value), *other)).unwrap_or(value)
}

impl AppSettings {
    /// CRF values that can be chosen.
    pub fn crf_values(&self) -> Vec<u8> {
        visible(CRF_VALUES.into_iter(), &self.hidden_crf)
    }

    /// Presets that can be chosen.
    pub fn presets(&self) -> Vec<u8> {
        visible(0..crate::commands::PRESETS, &self.hidden_presets)
    }

    /// Makes sure that what is chosen can be chosen.
    pub fn correct(&mut self) {
        self.hidden_crf.retain(|value| CRF_VALUES.contains(value));
        self.hidden_presets.retain(|value| *value < crate::commands::PRESETS);
        for hidden in [&mut self.hidden_crf, &mut self.hidden_presets] {
            hidden.sort_unstable();
            hidden.dedup();
        }
        if self.hidden_crf.len() == CRF_VALUES.len() {
            self.hidden_crf.clear();
        }
        if self.hidden_presets.len() == usize::from(crate::commands::PRESETS) {
            self.hidden_presets.clear();
        }
        self.auto_crf &= self.show_auto_crf;
        if !self.auto_crf {
            self.crf = nearest(self.crf, &self.crf_values());
        } else if !CRF_VALUES.contains(&self.crf) {
            // Only used when the search fails, so it may be hidden.
            self.crf = DEFAULT_CRF;
        }
        self.preset = nearest(self.preset, &self.presets());
    }

    /// Shows or hides a value. The last one stays.
    fn show(hidden: &mut Vec<u8>, all: usize, value: u8, shown: bool) {
        if shown {
            hidden.retain(|other| *other != value);
        } else if !hidden.contains(&value) && hidden.len() + 1 < all {
            hidden.push(value);
        }
    }

    pub fn show_crf(&mut self, value: u8, shown: bool) {
        Self::show(&mut self.hidden_crf, CRF_VALUES.len(), value, shown);
        self.correct();
    }

    pub fn show_preset(&mut self, value: u8, shown: bool) {
        Self::show(&mut self.hidden_presets, crate::commands::PRESETS.into(), value, shown);
        self.correct();
    }

    pub fn parse_accent(value: &str) -> Option<(u8, u8, u8)> {
        let value = value.strip_prefix('#')?;
        if value.len() != 6 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        Some((
            u8::from_str_radix(&value[0..2], 16).ok()?,
            u8::from_str_radix(&value[2..4], 16).ok()?,
            u8::from_str_radix(&value[4..6], 16).ok()?,
        ))
    }

    pub fn is_valid_theme(theme: &str) -> bool {
        matches!(theme, "system" | "light" | "dark")
    }

    pub fn closes_to_tray(&self) -> bool {
        TRAY && self.close_to_tray
    }

    pub fn minimizes_to_tray(&self) -> bool {
        TRAY && self.minimize_to_tray
    }
}

/// Settings are kept in AppData\Roaming\LTF\LTF AV1 Encoder.
pub fn config_path() -> Result<PathBuf, String> {
    // Debug builds only: a separate data folder, for previews and tests.
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("LTF_DATA_DIR") {
        return Ok(PathBuf::from(folder).join("settings.json"));
    }
    directories::ProjectDirs::from("", "LTF", "LTF AV1 Encoder")
        .and_then(|folders| folders.config_dir().parent().map(|folder| folder.join("settings.json")))
        .ok_or_else(|| "Cannot locate application settings".into())
}

/// A debug build with a data folder of its own, next to the installed app.
pub fn is_separate() -> bool {
    cfg!(debug_assertions) && std::env::var_os("LTF_DATA_DIR").is_some()
}

/// A separate copy that runs everything on a hidden desktop, which has no
/// notification area.
pub fn is_hidden_test() -> bool {
    is_separate() && std::env::var_os("LTF_HIDDEN_TEST").is_some()
}

/// A separate copy that only shows the window, without a background process.
pub fn is_preview() -> bool {
    is_separate() && !is_hidden_test()
}

pub fn load() -> Result<AppSettings, String> {
    load_from(&config_path()?)
}

fn load_from(path: &Path) -> Result<AppSettings, String> {
    if !path.exists() {
        return Ok(path.parent().and_then(crate::old::load).unwrap_or_default());
    }
    let contents = std::fs::read_to_string(path).map_err(|_| "Cannot read settings")?;
    let mut settings: AppSettings = serde_json::from_str(&contents).map_err(|_| "Invalid settings file")?;
    settings.correct();
    Ok(settings)
}

/// The list of files as it was when the app ended.
fn queue_path() -> Result<PathBuf, String> {
    Ok(config_path()?.with_file_name("queue.json"))
}

pub fn load_queue() -> Vec<crate::queue::Item> {
    let read = || serde_json::from_slice(&std::fs::read(queue_path().ok()?).ok()?).ok();
    read().unwrap_or_default()
}

pub fn save_queue(items: &[crate::queue::Item]) -> Result<(), String> {
    save_to(&queue_path()?, &items)
}

pub fn save(settings: &AppSettings) -> Result<(), String> {
    save_to(&config_path()?, settings)
}

fn save_to(path: &Path, settings: &impl Serialize) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("Invalid settings path")?)
        .map_err(|_| "Cannot create settings directory")?;
    let data = serde_json::to_vec_pretty(settings).map_err(|_| "Cannot serialize settings")?;
    atomicwrites::AtomicFile::new(path, atomicwrites::AllowOverwrite)
        .write(|file| std::io::Write::write_all(file, &data))
        .map_err(|_| "Cannot save settings".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_and_a_broken_file_is_not_taken_for_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        assert_eq!(load_from(&path).unwrap(), AppSettings::default());
        // From an earlier version, without the newer settings.
        std::fs::write(&path, r#"{"theme":"light"}"#).unwrap();
        let settings = load_from(&path).unwrap();
        assert_eq!(settings, AppSettings { theme: "light".into(), ..AppSettings::default() });
        save_to(&path, &settings).unwrap();
        assert_eq!(load_from(&path).unwrap(), settings);
        std::fs::write(&path, "broken").unwrap();
        assert!(load_from(&path).is_err());
    }

    #[test]
    fn only_shown_values_are_chosen_and_the_last_one_stays() {
        let mut settings = AppSettings { crf: 24, preset: 0, ..AppSettings::default() };
        settings.show_crf(24, false);
        assert_eq!(settings.crf, 22);
        // The fallback of the search may be hidden.
        settings.auto_crf = true;
        settings.show_crf(22, false);
        assert_eq!((settings.auto_crf, settings.crf), (true, 22));
        settings.show_auto_crf = false;
        settings.correct();
        assert_eq!((settings.auto_crf, settings.crf), (false, 20));
        for preset in 0..14 {
            settings.show_preset(preset, false);
        }
        assert_eq!((settings.presets(), settings.preset), (vec![13], 13));
        settings.show_preset(3, true);
        assert_eq!(settings.presets(), [3, 13]);
    }
}
