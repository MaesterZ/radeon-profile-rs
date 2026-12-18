//! Settings, kept in `~/.config/radeon-profile/settings.toml`.
//!
//! The first time, when that file does not exist, the settings are imported from the
//! configuration files of the C++ version ([`legacy`]). Those files are never written: once
//! the settings are saved, the TOML file is the only one read.
//!
//! The format of the TOML file is described in [`toml_file`]. Missing or malformed values fall
//! back to their defaults, with a warning in the log, so that a typo in a hand-edited file only
//! loses that value. When the file cannot be parsed at all, it is kept as `settings.toml.bak`
//! the next time the settings are saved.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::events::Events;
use crate::fan::FanCurve;
use crate::launch::LaunchProfile;

mod events_xml;
pub mod legacy;
pub mod toml_file;

pub use legacy::LegacyPaths;

const DIR: &str = "radeon-profile";
const FILE: &str = "settings.toml";

/// Name of the fan profile that always exists by default.
pub const DEFAULT_FAN_PROFILE: &str = "default";

/// Highest hysteresis of the fan curve, as in the spin box of the C++ version.
pub const MAX_HYSTERESIS_C: u32 = 20;

/// Accepted refresh intervals, in seconds.
pub const INTERVAL_RANGE_S: RangeInclusive<f64> = 0.1..=3600.0;

/// Location of the settings file, and of the files of the C++ version to import from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    /// The TOML file.
    pub file: PathBuf,
    /// Read when [`Self::file`] does not exist.
    pub legacy: LegacyPaths,
}

impl ConfigPaths {
    /// The files in `dir` (normally `~/.config/radeon-profile`).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            file: dir.join(FILE),
            legacy: LegacyPaths::in_dir(dir),
        }
    }

    /// The files of the current user, in `$XDG_CONFIG_HOME/radeon-profile` (or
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
        let dir = config.join(DIR);
        Some(Self {
            file: dir.join(FILE),
            legacy: LegacyPaths::resolve(&dir, home.as_deref()),
        })
    }
}

/// The settings. Defaults are those of the C++ version.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Fan profiles by name. Never empty: holds at least [`DEFAULT_FAN_PROFILE`].
    pub fan_profiles: BTreeMap<String, FanCurve>,
    /// The selected fan profile (`fanProfileName`).
    pub fan_profile_name: String,
    /// Hysteresis of the fan curve when cooling down, in °C (`temperatureHysteresis`).
    pub temperature_hysteresis_c: u32,
    /// Refresh interval in seconds (`updateInterval`).
    pub update_interval_s: f64,
    /// How often the Info tab reads the clock levels, in seconds.
    pub clock_levels_interval_s: f64,
    /// Launch profiles, in the order of the list (`<execProfile>`).
    pub launch_profiles: Vec<LaunchProfile>,
    /// Launch programs with the environment of the GUI, plus the variables of the profile;
    /// otherwise with the variables of the profile only (`appendSysEnv`).
    pub launch_with_system_env: bool,
    /// What double-clicking a launch profile does: run it (after asking) or edit it
    /// (`execDbcAction`).
    pub launch_double_click_edits: bool,
    /// Events by name (`<RPEvents>`).
    pub events: Events,
    /// Whether events are checked (`eventsTracking`).
    pub events_tracking: bool,
    /// Closing the window keeps the program running in the system tray (`closeToTray`).
    pub close_to_tray: bool,
    /// Minimizing the window hides it in the system tray (`minimizeToTray`). Not used yet.
    pub minimize_to_tray: bool,
    /// Start with the window hidden in the system tray (`startMinimized`).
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
    /// Reads the TOML file, or imports the files of the C++ version when it does not exist.
    /// Never fails: what cannot be read keeps its default.
    pub fn load(paths: &ConfigPaths) -> Self {
        match read_file(&paths.file) {
            Some(text) => {
                log::debug!("reading settings from {}", paths.file.display());
                toml_file::parse(&text).unwrap_or_else(|err| {
                    log::warn!("{}: {err}", paths.file.display());
                    Self::default()
                })
            }
            None if paths.legacy.exist() => {
                log::info!(
                    "importing the settings of the C++ version from {}",
                    paths.legacy.settings.display()
                );
                legacy::import(&paths.legacy)
            }
            None => Self::default(),
        }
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

    const LEGACY_SETTINGS: &str = "[General]\nfanProfileName=quiet\ntemperatureHysteresis=3\n";
    const LEGACY_AUX_STUFF: &str = r#"<auxStuff>
    <FanProfiles>
        <fanProfile name="quiet">
            <step temperature="40" speed="20"/>
            <step temperature="80" speed="60"/>
        </fanProfile>
    </FanProfiles>
</auxStuff>
"#;

    #[test]
    fn imports_then_saves_only_toml() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        assert_eq!(Settings::load(&paths), Settings::default());

        std::fs::write(&paths.legacy.settings, LEGACY_SETTINGS).unwrap();
        std::fs::write(&paths.legacy.aux_stuff, LEGACY_AUX_STUFF).unwrap();
        let mut settings = Settings::load(&paths);
        assert_eq!(settings.current_fan_profile().0, "quiet");
        assert_eq!(settings.temperature_hysteresis_c, 3);

        settings.temperature_hysteresis_c = 5;
        settings.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths), settings);

        // The files of the C++ version are left alone, and no temporary file is left over.
        assert_eq!(
            std::fs::read_to_string(&paths.legacy.settings).unwrap(),
            LEGACY_SETTINGS
        );
        assert_eq!(
            std::fs::read_to_string(&paths.legacy.aux_stuff).unwrap(),
            LEGACY_AUX_STUFF
        );
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "radeon-profile-auxstuff",
                "radeon-profile-settings",
                "settings.toml"
            ]
        );
    }

    #[test]
    fn creates_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(&dir.path().join("a/b"));
        let mut settings = Settings::default();
        settings.fan_profiles.insert(
            "x".to_owned(),
            FanCurve::new(vec![FanPoint::new(30, 10)]).unwrap(),
        );
        settings.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths), settings);
    }

    #[test]
    fn unreadable_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        // Even with files of the C++ version around, a TOML file is never replaced by them.
        std::fs::write(&paths.legacy.settings, LEGACY_SETTINGS).unwrap();
        std::fs::write(&paths.file, "fan = [broken").unwrap();
        let settings = Settings::load(&paths);
        assert_eq!(settings, Settings::default());

        settings.save(&paths).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            "fan = [broken"
        );
        // A readable file is simply replaced.
        settings.save(&paths).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            "fan = [broken"
        );
    }

    #[test]
    fn config_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();

        let paths = ConfigPaths::resolve(None, Some(home.clone())).unwrap();
        assert_eq!(
            paths.file,
            home.join(".config/radeon-profile/settings.toml")
        );
        assert_eq!(
            paths.legacy.settings,
            home.join(".config/radeon-profile/radeon-profile-settings")
        );

        // XDG_CONFIG_HOME is honoured; the oldest files of the C++ version are found in HOME.
        std::fs::write(home.join(".radeon-profile-settings"), "").unwrap();
        let xdg = dir.path().join("xdg");
        let paths = ConfigPaths::resolve(Some(xdg.clone()), Some(home.clone())).unwrap();
        assert_eq!(paths.file, xdg.join("radeon-profile/settings.toml"));
        assert_eq!(paths.legacy.settings, home.join(".radeon-profile-settings"));

        assert_eq!(ConfigPaths::resolve(None, None), None);
    }
}
