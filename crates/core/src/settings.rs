//! Settings, kept in `~/.config/radeon-profile/settings.toml`.
//!
//! The format of the TOML file is described in [`toml_file`]. Missing or malformed values fall
//! back to their defaults, so that a typo in a hand-edited file only loses that value. When the
//! file cannot be read at all, it is kept as `settings.toml.bak` the next time the settings are
//! saved. Either way, [`Settings::load`] reports it ([`LoadReport`]) so the user can be told.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::events::Events;
use crate::fan::FanCurve;
use crate::launch::LaunchProfile;

pub mod toml_file;

const DIR: &str = "radeon-profile";
const FILE: &str = "settings.toml";

/// Name of the fan profile that always exists by default.
pub const DEFAULT_FAN_PROFILE: &str = "default";

/// Highest hysteresis of the fan curve, as in the spin box of the C++ version.
pub const MAX_HYSTERESIS_C: u32 = 20;

/// Accepted refresh intervals, in seconds.
pub const INTERVAL_RANGE_S: RangeInclusive<f64> = 0.1..=3600.0;

/// Location of the settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    /// The TOML file.
    pub file: PathBuf,
}

impl ConfigPaths {
    /// The file in `dir` (normally `~/.config/radeon-profile`).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            file: dir.join(FILE),
        }
    }

    /// The file of the current user, in `$XDG_CONFIG_HOME/radeon-profile` (or
    /// `~/.config/radeon-profile`). `None` when neither `HOME` nor `XDG_CONFIG_HOME` is set.
    pub fn for_user() -> Option<Self> {
        let var = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        Self::resolve(var("XDG_CONFIG_HOME"), var("HOME"))
    }

    fn resolve(xdg_config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<Self> {
        let config = xdg_config_home.or_else(|| home.as_ref().map(|h| h.join(".config")))?;
        Some(Self::in_dir(&config.join(DIR)))
    }
}

/// What went wrong while loading the settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadReport {
    /// The file could not be read at all: the defaults are used.
    pub error: Option<String>,
    /// Values that were ignored, and keep their default.
    pub ignored: Vec<String>,
}

impl LoadReport {
    pub fn is_empty(&self) -> bool {
        self.error.is_none() && self.ignored.is_empty()
    }
}

/// The settings. Defaults are those of the C++ version.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Fan profiles by name. Never empty: holds at least [`DEFAULT_FAN_PROFILE`].
    pub fan_profiles: BTreeMap<String, FanCurve>,
    /// The selected fan profile (`fan.profile`).
    pub fan_profile_name: String,
    /// Hysteresis of the fan curve when cooling down, in °C (`fan.hysteresis_c`).
    pub temperature_hysteresis_c: u32,
    /// Refresh interval in seconds (`general.update_interval_s`).
    pub update_interval_s: f64,
    /// How often the Info tab reads the clock levels, in seconds
    /// (`general.clock_levels_interval_s`).
    pub clock_levels_interval_s: f64,
    /// Launch profiles, in the order of the list (`launch_profiles`).
    pub launch_profiles: Vec<LaunchProfile>,
    /// Launch programs with the environment of the GUI, plus the variables of the profile;
    /// otherwise with the variables of the profile only (`launch.with_system_env`).
    pub launch_with_system_env: bool,
    /// What double-clicking a launch profile does: run it (after asking) or edit it
    /// (`launch.double_click_edits`).
    pub launch_double_click_edits: bool,
    /// Events by name (`events`).
    pub events: Events,
    /// Whether events are checked (`general.events_enabled`).
    pub events_tracking: bool,
    /// Closing the window keeps the program running in the system tray (`window.close_to_tray`).
    pub close_to_tray: bool,
    /// Minimizing the window hides it in the system tray (`window.minimize_to_tray`). Not used yet.
    pub minimize_to_tray: bool,
    /// Start with the window hidden in the system tray (`window.start_minimized`).
    pub start_minimized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fan_profiles: BTreeMap::from([(DEFAULT_FAN_PROFILE.to_owned(), FanCurve::default())]),
            fan_profile_name: DEFAULT_FAN_PROFILE.to_owned(),
            temperature_hysteresis_c: 0,
            update_interval_s: 1.0,
            clock_levels_interval_s: 3.0,
            launch_profiles: Vec::new(),
            launch_with_system_env: true,
            launch_double_click_edits: false,
            events: Events::new(),
            events_tracking: false,
            close_to_tray: false,
            minimize_to_tray: false,
            start_minimized: false,
        }
    }
}

impl Settings {
    /// Reads the TOML file. Never fails: what cannot be read keeps its default, and is
    /// reported.
    pub fn load(paths: &ConfigPaths) -> (Self, LoadReport) {
        let text = match std::fs::read_to_string(&paths.file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), LoadReport::default());
            }
            Err(err) => return Self::unreadable(paths, err.to_string()),
        };
        log::debug!("reading settings from {}", paths.file.display());
        match toml_file::parse(&text) {
            Ok((settings, ignored)) => (
                settings,
                LoadReport {
                    error: None,
                    ignored,
                },
            ),
            Err(err) => Self::unreadable(paths, err.to_string()),
        }
    }

    fn unreadable(paths: &ConfigPaths, error: String) -> (Self, LoadReport) {
        log::warn!("{}: {error}", paths.file.display());
        let report = LoadReport {
            error: Some(error),
            ignored: Vec::new(),
        };
        (Self::default(), report)
    }

    /// The selected fan profile, or `default` when the selected one does not exist.
    pub fn current_fan_profile(&self) -> (&str, &FanCurve) {
        self.fan_profiles
            .get_key_value(&self.fan_profile_name)
            .or_else(|| self.fan_profiles.get_key_value(DEFAULT_FAN_PROFILE))
            .or_else(|| self.fan_profiles.iter().next())
            .map(|(name, curve)| (name.as_str(), curve))
            .unwrap_or((DEFAULT_FAN_PROFILE, &DEFAULT_CURVE))
    }

    /// Writes the TOML file, creating its directory. A file that cannot be parsed is kept as
    /// `settings.toml.bak` rather than overwritten.
    pub fn save(&self, paths: &ConfigPaths) -> Result<()> {
        if let Some(dir) = paths.file.parent() {
            std::fs::create_dir_all(dir).map_err(|err| Error::io(dir, err))?;
        }
        if let Some(old) = read_file(&paths.file)
            && toml_file::parse(&old).is_err()
        {
            let backup = with_suffix(&paths.file, ".bak");
            log::warn!(
                "keeping the unreadable {} as {}",
                paths.file.display(),
                backup.display()
            );
            std::fs::rename(&paths.file, &backup).map_err(|err| Error::io(&backup, err))?;
        }
        write_atomically(&paths.file, &toml_file::render(self))
    }
}

static DEFAULT_CURVE: std::sync::LazyLock<FanCurve> = std::sync::LazyLock::new(FanCurve::default);

fn read_file(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            log::warn!("cannot read {}: {err}", path.display());
            None
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes `contents` to a temporary file next to `path`, then renames it over `path`, so a
/// crash never leaves a half-written file. The directory is the user's own, not a shared one.
fn write_atomically(path: &Path, contents: &str) -> Result<()> {
    let tmp = with_suffix(path, ".new");

    let mut file = std::fs::File::create(&tmp).map_err(|err| Error::io(&tmp, err))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|err| Error::io(&tmp, err))?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|err| Error::io(path, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fan::FanPoint;

    #[test]
    fn save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(&dir.path().join("a/b"));
        assert_eq!(
            Settings::load(&paths),
            (Settings::default(), LoadReport::default())
        );

        let mut settings = Settings::default();
        settings.fan_profiles.insert(
            "x".to_owned(),
            FanCurve::new(vec![FanPoint::new(30, 10)]).unwrap(),
        );
        settings.temperature_hysteresis_c = 5;
        settings.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths).0, settings);

        // No temporary file is left over.
        let names: Vec<_> = std::fs::read_dir(dir.path().join("a/b"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        assert_eq!(names, ["settings.toml"]);
    }

    #[test]
    fn unreadable_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(&paths.file, "fan = [broken").unwrap();
        let (settings, report) = Settings::load(&paths);
        assert_eq!(settings, Settings::default());
        assert!(report.error.is_some() && report.ignored.is_empty());

        settings.save(&paths).unwrap();
        let backup = dir.path().join("settings.toml.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "fan = [broken");
        // A readable file is simply replaced.
        settings.save(&paths).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "fan = [broken");
    }

    #[test]
    fn ignored_values_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(&paths.file, "[fan]\nhysteresis_c = \"high\"\n").unwrap();
        let (settings, report) = Settings::load(&paths);
        assert_eq!(settings, Settings::default());
        assert_eq!(report.error, None);
        assert_eq!(report.ignored.len(), 1, "{report:?}");
        assert!(!report.is_empty());

        // A directory in place of the file cannot be read.
        let paths = ConfigPaths {
            file: dir.path().to_owned(),
        };
        assert!(Settings::load(&paths).1.error.is_some());
    }

    #[test]
    fn config_paths() {
        let home = PathBuf::from("/home/u");
        let paths = ConfigPaths::resolve(None, Some(home.clone())).unwrap();
        assert_eq!(
            paths.file,
            home.join(".config/radeon-profile/settings.toml")
        );

        let xdg = PathBuf::from("/xdg");
        let paths = ConfigPaths::resolve(Some(xdg.clone()), Some(home)).unwrap();
        assert_eq!(paths.file, xdg.join("radeon-profile/settings.toml"));

        assert_eq!(ConfigPaths::resolve(None, None), None);
    }
}
