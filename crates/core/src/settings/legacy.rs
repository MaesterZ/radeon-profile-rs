//! Import of the configuration files of the C++ version, which are only read, never written.
//!
//! The C++ GUI keeps its options in `radeon-profile-settings` (Qt's INI format) and its fan
//! profiles, launch profiles, events and plots in `radeon-profile-auxstuff` (XML), both in
//! `~/.config/radeon-profile/`. Older versions used `~/.radeon-profile-settings` and
//! `~/.radeon-profile-auxstuff`; like the C++ code, those are read when the newer files do not
//! exist.
//!
//! Missing or malformed files and entries fall back to the defaults, with a warning in the log.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{MAX_HYSTERESIS_C, Settings, events_xml, read_file};
use crate::fan::{FanCurve, FanPoint};
use crate::launch;

const SETTINGS_FILE: &str = "radeon-profile-settings";
const AUX_STUFF_FILE: &str = "radeon-profile-auxstuff";

/// Location of the two configuration files of the C++ version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyPaths {
    pub settings: PathBuf,
    pub aux_stuff: PathBuf,
}

impl LegacyPaths {
    /// The files in `dir` (normally `~/.config/radeon-profile`).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            settings: dir.join(SETTINGS_FILE),
            aux_stuff: dir.join(AUX_STUFF_FILE),
        }
    }

    /// The files in `config_dir`, or the older ones in `home` when only those exist.
    pub(super) fn resolve(config_dir: &Path, home: Option<&Path>) -> Self {
        let current = Self::in_dir(config_dir);
        match home {
            Some(home) if !current.settings.exists() => {
                let older = Self {
                    settings: home.join(format!(".{SETTINGS_FILE}")),
                    aux_stuff: home.join(format!(".{AUX_STUFF_FILE}")),
                };
                if older.settings.exists() {
                    older
                } else {
                    current
                }
            }
            _ => current,
        }
    }

    /// Whether there is anything to import.
    pub fn exist(&self) -> bool {
        self.settings.exists() || self.aux_stuff.exists()
    }
}

/// Reads both files. Never fails: what cannot be read keeps its default.
pub(super) fn import(paths: &LegacyPaths) -> Settings {
    let mut settings = Settings::default();

    if let Some(text) = read_file(&paths.settings) {
        apply_ini(&mut settings, &parse_ini(&text));
    }

    if let Some(text) = read_file(&paths.aux_stuff) {
        match parse_fan_profiles(&text) {
            Ok(profiles) if !profiles.is_empty() => settings.fan_profiles = profiles,
            Ok(_) => {}
            Err(err) => log::warn!("{}: {err}", paths.aux_stuff.display()),
        }
        if let Ok(profiles) = launch::xml::parse(&text) {
            settings.launch_profiles = profiles;
        }
        if let Ok(events) = events_xml::parse_events(&text) {
            settings.events = events;
        }
    }

    settings
}

fn apply_ini(settings: &mut Settings, values: &BTreeMap<String, String>) {
    let get = |key: &str| values.get(key).map(String::as_str);

    if let Some(name) = get("fanProfileName").filter(|n| !n.is_empty()) {
        settings.fan_profile_name = name.to_owned();
    }
    if let Some(value) = get("temperatureHysteresis") {
        match value.parse::<u32>() {
            Ok(h) if h <= MAX_HYSTERESIS_C => settings.temperature_hysteresis_c = h,
            _ => log::warn!("ignoring temperatureHysteresis={value:?}"),
        }
    }
    match get("appendSysEnv") {
        Some("true") => settings.launch_with_system_env = true,
        Some("false") => settings.launch_with_system_env = false,
        Some(value) => log::warn!("ignoring appendSysEnv={value:?}"),
        None => {}
    }
    match get("execDbcAction") {
        Some("0") => settings.launch_double_click_edits = false,
        Some("1") => settings.launch_double_click_edits = true,
        Some(value) => log::warn!("ignoring execDbcAction={value:?}"),
        None => {}
    }
    if let Some(value) = get("eventsTracking") {
        settings.events_tracking = value == "true";
    }
    for (key, slot) in [
        ("closeToTray", &mut settings.close_to_tray),
        ("minimizeToTray", &mut settings.minimize_to_tray),
        ("startMinimized", &mut settings.start_minimized),
    ] {
        match get(key) {
            Some("true") => *slot = true,
            Some("false") => *slot = false,
            Some(value) => log::warn!("ignoring {key}={value:?}"),
            None => {}
        }
    }
    for (key, slot) in [
        ("updateInterval", &mut settings.update_interval_s),
        ("clockLevelsInterval", &mut settings.clock_levels_interval_s),
    ] {
        if let Some(value) = get(key) {
            match value.parse::<f64>() {
                Ok(s) if super::INTERVAL_RANGE_S.contains(&s) => *slot = s,
                _ => log::warn!("ignoring {key}={value:?}"),
            }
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
    // First half of a UTF-16 surrogate pair written as two `\x` escapes.
    let mut high_surrogate: Option<u32> = None;
    while let Some(c) = chars.next() {
        if c != '\\' || chars.peek() != Some(&'x') {
            high_surrogate = None;
        }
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
                    match (high_surrogate.take(), code) {
                        (_, 0xd800..=0xdbff) => high_surrogate = Some(code),
                        (Some(high), 0xdc00..=0xdfff) => out.extend(char::from_u32(
                            0x10000 + ((high - 0xd800) << 10) + (code - 0xdc00),
                        )),
                        _ => out.extend(char::from_u32(code)),
                    }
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
    use crate::settings::DEFAULT_FAN_PROFILE;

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
        let paths = LegacyPaths::in_dir(dir.path());
        std::fs::write(&paths.settings, SETTINGS).unwrap();
        std::fs::write(&paths.aux_stuff, AUX_STUFF).unwrap();

        let settings = import(&paths);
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
        let paths = LegacyPaths::in_dir(dir.path());
        assert_eq!(import(&paths), Settings::default());

        std::fs::write(
            &paths.settings,
            "fanProfileName=gone\ntemperatureHysteresis=-4\n",
        )
        .unwrap();
        std::fs::write(&paths.aux_stuff, "not xml").unwrap();
        let settings = import(&paths);
        assert_eq!(settings.temperature_hysteresis_c, 0);
        // The selected profile does not exist: fall back to the default one.
        assert_eq!(
            settings.current_fan_profile(),
            (DEFAULT_FAN_PROFILE, &FanCurve::default())
        );
    }

    #[test]
    fn ini_unescaping() {
        assert_eq!(unescape_ini(r"caf\x00e9\x0031"), "caf\u{e9}1");
        assert_eq!(unescape_ini(r"\xd83d\xde00 fan"), "\u{1f600} fan");
        assert_eq!(unescape_ini(r#""a, b; c=d""#), "a, b; c=d");
        assert_eq!(
            unescape_ini(r#"back\\slash \"quote\""#),
            r#"back\slash "quote""#
        );
    }

    #[test]
    fn other_options() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LegacyPaths::in_dir(dir.path());
        std::fs::write(
            &paths.settings,
            "[General]\ncloseToTray=true\nminimizeToTray=false\nstartMinimized=bogus\n\
             appendSysEnv=false\nexecDbcAction=1\neventsTracking=true\nclockLevelsInterval=0\n",
        )
        .unwrap();
        let settings = import(&paths);
        assert!(settings.close_to_tray);
        assert!(!settings.minimize_to_tray);
        assert!(!settings.start_minimized);
        assert!(!settings.launch_with_system_env);
        assert!(settings.launch_double_click_edits);
        assert!(settings.events_tracking);
        assert_eq!(settings.clock_levels_interval_s, 3.0);
    }

    #[test]
    fn paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let config = home.join(".config/radeon-profile");
        std::fs::create_dir_all(&config).unwrap();

        // Nothing exists: the current location.
        let paths = LegacyPaths::resolve(&config, Some(&home));
        assert_eq!(paths, LegacyPaths::in_dir(&config));
        assert!(!paths.exist());

        // Only the older files exist: use them.
        std::fs::write(home.join(".radeon-profile-settings"), "").unwrap();
        let paths = LegacyPaths::resolve(&config, Some(&home));
        assert_eq!(paths.settings, home.join(".radeon-profile-settings"));
        assert_eq!(paths.aux_stuff, home.join(".radeon-profile-auxstuff"));
        assert!(paths.exist());

        // The current settings file wins.
        std::fs::write(config.join("radeon-profile-settings"), "").unwrap();
        assert_eq!(
            LegacyPaths::resolve(&config, Some(&home)),
            LegacyPaths::in_dir(&config)
        );
    }
}
