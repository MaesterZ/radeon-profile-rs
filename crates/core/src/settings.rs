//! Settings of the C++ version, read from `~/.config/radeon-profile/`.
//!
//! The C++ GUI keeps its options in `radeon-profile-settings` (Qt's INI format) and its fan
//! profiles, events and plots in `radeon-profile-auxstuff` (XML). Older versions used
//! `~/.radeon-profile-settings` and `~/.radeon-profile-auxstuff`; like the C++ code, those
//! are read when the new settings file does not exist.
//!
//! The files are only read. Missing or malformed files and entries fall back to the C++
//! defaults, with a warning in the log.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::fan::{FanCurve, FanPoint};

const SETTINGS_FILE: &str = "radeon-profile-settings";
const AUX_STUFF_FILE: &str = "radeon-profile-auxstuff";

/// Name of the fan profile the C++ version always has.
pub const DEFAULT_FAN_PROFILE: &str = "default";

/// Location of the two configuration files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    pub settings: PathBuf,
    pub aux_stuff: PathBuf,
}

impl ConfigPaths {
    /// The files in `dir` (normally `~/.config/radeon-profile`).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            settings: dir.join(SETTINGS_FILE),
            aux_stuff: dir.join(AUX_STUFF_FILE),
        }
    }

    /// The files of the current user: `$XDG_CONFIG_HOME/radeon-profile` (or
    /// `~/.config/radeon-profile`), or the legacy files in the home directory when the new
    /// settings file does not exist. `None` when neither `HOME` nor `XDG_CONFIG_HOME` is set.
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
        let current = Self::in_dir(&config.join("radeon-profile"));
        match home {
            Some(home) if !current.settings.exists() => {
                let legacy = Self {
                    settings: home.join(format!(".{SETTINGS_FILE}")),
                    aux_stuff: home.join(format!(".{AUX_STUFF_FILE}")),
                };
                Some(if legacy.settings.exists() {
                    legacy
                } else {
                    current
                })
            }
            _ => Some(current),
        }
    }
}

/// The settings used so far by the Rust version. Defaults are those of the C++ version.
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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fan_profiles: BTreeMap::from([(DEFAULT_FAN_PROFILE.to_owned(), FanCurve::default())]),
            fan_profile_name: DEFAULT_FAN_PROFILE.to_owned(),
            temperature_hysteresis_c: 0,
            update_interval_s: 1.0,
        }
    }
}

impl Settings {
    /// Reads both files. Never fails: what cannot be read keeps its default.
    pub fn load(paths: &ConfigPaths) -> Self {
        let mut settings = Self::default();

        if let Some(text) = read_file(&paths.settings) {
            settings.apply_ini(&parse_ini(&text));
        }

        if let Some(text) = read_file(&paths.aux_stuff) {
            match parse_fan_profiles(&text) {
                Ok(profiles) if !profiles.is_empty() => settings.fan_profiles = profiles,
                Ok(_) => {}
                Err(err) => log::warn!("{}: {err}", paths.aux_stuff.display()),
            }
        }

        settings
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

    fn apply_ini(&mut self, values: &BTreeMap<String, String>) {
        let get = |key: &str| values.get(key).map(String::as_str);

        if let Some(name) = get("fanProfileName").filter(|n| !n.is_empty()) {
            self.fan_profile_name = name.to_owned();
        }
        if let Some(value) = get("temperatureHysteresis") {
            match value.parse::<u32>() {
                Ok(h) if h <= MAX_HYSTERESIS_C => self.temperature_hysteresis_c = h,
                _ => log::warn!("ignoring temperatureHysteresis={value:?}"),
            }
        }
        if let Some(value) = get("updateInterval") {
            match value.parse::<f64>() {
                Ok(s) if (0.1..=3600.0).contains(&s) => self.update_interval_s = s,
                _ => log::warn!("ignoring updateInterval={value:?}"),
            }
        }
    }
}

/// Same limit as the spin box of the C++ version.
const MAX_HYSTERESIS_C: u32 = 20;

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

/// Reads the `[General]` section of a `QSettings` INI file. Keys of other sections are
/// returned as `section/key`, as Qt does.
fn parse_ini(text: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let mut section = String::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = if name == "General" {
                String::new()
            } else {
                format!("{name}/")
            };
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            values.insert(
                format!("{section}{}", key.trim()),
                unescape_ini(value.trim()),
            );
        }
    }
    values
}

/// Undoes the escaping of `QSettings`: optional double quotes, backslash escapes and
/// `\xHHHH` for characters outside ASCII.
fn unescape_ini(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {} // quotes only delimit; their content is unescaped the same way
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') => out.push('\0'),
                Some('x') => {
                    let mut code = 0u32;
                    let mut digits = 0;
                    while digits < 4
                        && let Some(d) = chars.peek().and_then(|c| c.to_digit(16))
                    {
                        code = code * 16 + d;
                        digits += 1;
                        chars.next();
                    }
                    out.extend(char::from_u32(code));
                }
                Some(other) => out.push(other),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// Reads the `<fanProfile>` elements of `radeon-profile-auxstuff`.
///
/// As in the C++ version, a temperature listed twice keeps its last speed. Steps that are not
/// numbers or are out of range are skipped (the C++ version read them as 0), and so are
/// profiles left without steps.
fn parse_fan_profiles(xml: &str) -> Result<BTreeMap<String, FanCurve>, roxmltree::Error> {
    let doc = roxmltree::Document::parse(xml)?;
    let mut profiles = BTreeMap::new();

    for profile in doc.descendants().filter(|n| n.has_tag_name("fanProfile")) {
        let name = profile.attribute("name").unwrap_or_default();
        let mut steps = BTreeMap::new();
        for step in profile.children().filter(|n| n.has_tag_name("step")) {
            let number = |attr| step.attribute(attr)?.trim().parse::<u32>().ok();
            match (number("temperature"), number("speed")) {
                (Some(temp), Some(speed))
                    if FanCurve::new(vec![FanPoint::new(temp, speed)]).is_ok() =>
                {
                    steps.insert(temp, speed);
                }
                _ => log::warn!(
                    "fan profile {name:?}: skipping step temperature={:?} speed={:?}",
                    step.attribute("temperature").unwrap_or_default(),
                    step.attribute("speed").unwrap_or_default(),
                ),
            }
        }

        let points = steps
            .into_iter()
            .map(|(temp, speed)| FanPoint::new(temp, speed))
            .collect();
        match FanCurve::new(points) {
            Ok(curve) => {
                profiles.insert(name.to_owned(), curve);
            }
            Err(err) => log::warn!("skipping fan profile {name:?}: {err}"),
        }
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUX_STUFF: &str = r#"<?xml version="1.0"?>
<auxStuff>
    <RPEvents/>
    <FanProfiles>
        <fanProfile name="default">
            <step temperature="49" speed="0"/>
            <step temperature="50" speed="10"/>
            <step temperature="70" speed="20"/>
            <step temperature="100" speed="100"/>
        </fanProfile>
        <fanProfile name="quiet &amp; cool">
            <step temperature="60" speed="30"/>
            <step temperature="40" speed="20"/>
            <step temperature="60" speed="50"/>
            <step temperature="abc" speed="50"/>
            <step temperature="70" speed="150"/>
        </fanProfile>
        <fanProfile name="broken">
            <step temperature="" speed="50"/>
        </fanProfile>
    </FanProfiles>
    <Plots/>
</auxStuff>
"#;

    const SETTINGS: &str = "[General]\n\
                            fanMode=2\n\
                            fanProfileName=\"quiet & cool\"\n\
                            temperatureHysteresis=3\n\
                            updateInterval=0.5\n\
                            windowGeometry=@Rect(406 263 960 600)\n";

    fn curve(points: &[(u32, u32)]) -> FanCurve {
        FanCurve::new(points.iter().map(|&(t, p)| FanPoint::new(t, p)).collect()).unwrap()
    }

    #[test]
    fn fan_profiles() {
        let profiles = parse_fan_profiles(AUX_STUFF).unwrap();
        assert_eq!(
            profiles.keys().collect::<Vec<_>>(),
            ["default", "quiet & cool"]
        );
        assert_eq!(
            profiles["default"],
            curve(&[(49, 0), (50, 10), (70, 20), (100, 100)])
        );
        // Duplicate temperature: the last speed wins. Invalid steps are skipped.
        assert_eq!(profiles["quiet & cool"], curve(&[(40, 20), (60, 50)]));
    }

    #[test]
    fn malformed_xml() {
        assert!(parse_fan_profiles("<auxStuff><fanProfile></auxStuff>").is_err());
    }

    #[test]
    fn ini_values() {
        let values =
            parse_ini("[General]\na=1\nb = \"x, y\"\nc=caf\\xe9 \\\"ok\\\"\n[Other]\na=2\n");
        assert_eq!(values["a"], "1");
        assert_eq!(values["b"], "x, y");
        assert_eq!(values["c"], "café \"ok\"");
        assert_eq!(values["Other/a"], "2");
    }

    #[test]
    fn load_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(&paths.settings, SETTINGS).unwrap();
        std::fs::write(&paths.aux_stuff, AUX_STUFF).unwrap();

        let settings = Settings::load(&paths);
        assert_eq!(settings.fan_profile_name, "quiet & cool");
        assert_eq!(settings.temperature_hysteresis_c, 3);
        assert_eq!(settings.update_interval_s, 0.5);
        let (name, curve) = settings.current_fan_profile();
        assert_eq!(name, "quiet & cool");
        assert_eq!(curve.points().len(), 2);
    }

    #[test]
    fn missing_or_bad_files_give_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        assert_eq!(Settings::load(&paths), Settings::default());

        std::fs::write(
            &paths.settings,
            "fanProfileName=gone\ntemperatureHysteresis=-4\n",
        )
        .unwrap();
        std::fs::write(&paths.aux_stuff, "not xml").unwrap();
        let settings = Settings::load(&paths);
        assert_eq!(settings.temperature_hysteresis_c, 0);
        // The selected profile does not exist: fall back to the default one.
        assert_eq!(
            settings.current_fan_profile(),
            (DEFAULT_FAN_PROFILE, &FanCurve::default())
        );
    }

    #[test]
    fn config_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();

        // Nothing exists: the new location.
        let paths = ConfigPaths::resolve(None, Some(home.clone())).unwrap();
        assert_eq!(
            paths.settings,
            home.join(".config/radeon-profile/radeon-profile-settings")
        );

        // Only the legacy files exist: use them.
        std::fs::write(home.join(".radeon-profile-settings"), "").unwrap();
        let paths = ConfigPaths::resolve(None, Some(home.clone())).unwrap();
        assert_eq!(paths.settings, home.join(".radeon-profile-settings"));
        assert_eq!(paths.aux_stuff, home.join(".radeon-profile-auxstuff"));

        // The new settings file wins, and XDG_CONFIG_HOME is honoured.
        let xdg = dir.path().join("xdg");
        std::fs::create_dir_all(xdg.join("radeon-profile")).unwrap();
        std::fs::write(xdg.join("radeon-profile/radeon-profile-settings"), "").unwrap();
        let paths = ConfigPaths::resolve(Some(xdg.clone()), Some(home)).unwrap();
        assert_eq!(
            paths.aux_stuff,
            xdg.join("radeon-profile/radeon-profile-auxstuff")
        );

        assert_eq!(ConfigPaths::resolve(None, None), None);
    }
}
