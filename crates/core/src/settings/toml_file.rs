//! The format of `settings.toml`:
//!
//! ```toml
//! version = 1
//!
//! [general]
//! update_interval_s = 1.0
//! clock_levels_interval_s = 3.0
//! events_enabled = false
//!
//! [window]
//! close_to_tray = false
//! minimize_to_tray = false
//! start_minimized = false
//!
//! [fan]
//! profile = "default"
//! hysteresis_c = 0
//!
//! [fan_profiles]
//! # [temperature °C, fan speed %] points
//! default = [[0, 0], [65, 100]]
//!
//! [launch]
//! with_system_env = true
//! double_click_edits = false
//!
//! [[launch_profiles]]
//! name = "gears"
//! binary = "/usr/bin/glxgears"
//! arguments = "-info"
//! env = ["vblank_mode=0"]
//! log_file = ""
//! log_file_append_date = false
//!
//! [events.hot]
//! enabled = true
//! trigger = "temperature"   # or "binary"
//! temperature_c = 75
//! binary = ""
//! power_profile = 1         # optional
//! power_level = "high"      # optional
//! fan = "fixed"             # "no_change", "auto", "fixed" or "profile"
//! fan_percent = 80
//! fan_profile = ""
//! ```
//!
//! Every key is optional. A value of the wrong type or out of range keeps its default, and an
//! invalid fan profile, launch profile or event is skipped. Each is reported by [`parse`] (and
//! logged) so that the user can be told.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{INTERVAL_RANGE_S, MAX_HYSTERESIS_C, Settings};
use crate::events::{Event, FanAction, MAX_TEMPERATURE_C, Trigger};
use crate::fan::{FanCurve, FanPoint};
use crate::launch::{EnvVar, LaunchProfile, is_valid_env_name};

/// Version of the format, written as `version`. Files of a newer version are not read.
pub const VERSION: u32 = 1;

const HEADER: &str = "\
# Settings of radeon-profile. The program rewrites this file when settings change: edit it
# while the program is not running.

";

/// Why a file could not be read at all.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("{0}")]
    Syntax(#[from] toml::de::Error),
    #[error("written by a newer version of radeon-profile (format {0}, this one reads {VERSION})")]
    NewerVersion(i64),
}

/// Reads a settings file. Also returns what was ignored in it, one message per value.
pub fn parse(text: &str) -> Result<(Settings, Vec<String>), ParseError> {
    let table: toml::Table = toml::from_str(text)?;
    if let Some(version) = table.get("version").and_then(toml::Value::as_integer)
        && version > i64::from(VERSION)
    {
        return Err(ParseError::NewerVersion(version));
    }

    let problems = Problems::default();
    let mut s = Settings::default();

    let general = Section::new(&table, "general", &problems);
    for (key, slot) in [
        ("update_interval_s", &mut s.update_interval_s),
        ("clock_levels_interval_s", &mut s.clock_levels_interval_s),
    ] {
        if let Some(value) = general.get::<f64>(key) {
            if INTERVAL_RANGE_S.contains(&value) {
                *slot = value;
            } else {
                general.ignore(key, value);
            }
        }
    }
    general.set(&mut s.events_tracking, "events_enabled");

    let window = Section::new(&table, "window", &problems);
    window.set(&mut s.close_to_tray, "close_to_tray");
    window.set(&mut s.minimize_to_tray, "minimize_to_tray");
    window.set(&mut s.start_minimized, "start_minimized");

    let fan = Section::new(&table, "fan", &problems);
    if let Some(name) = fan.get::<String>("profile").filter(|n| !n.is_empty()) {
        s.fan_profile_name = name;
    }
    if let Some(value) = fan.get::<u32>("hysteresis_c") {
        if value <= MAX_HYSTERESIS_C {
            s.temperature_hysteresis_c = value;
        } else {
            fan.ignore("hysteresis_c", value);
        }
    }

    let profiles: BTreeMap<String, FanCurve> =
        entries::<Vec<[u32; 2]>>(&table, "fan_profiles", &problems)
            .filter_map(|(name, points)| {
                let points = points.iter().map(|&[t, p]| FanPoint::new(t, p)).collect();
                FanCurve::new(points)
                    .inspect_err(|err| problems.add(format!("fan profile {name:?} skipped: {err}")))
                    .ok()
                    .map(|curve| (name, curve))
            })
            .collect();
    if !profiles.is_empty() {
        s.fan_profiles = profiles;
    }

    let launch = Section::new(&table, "launch", &problems);
    launch.set(&mut s.launch_with_system_env, "with_system_env");
    launch.set(&mut s.launch_double_click_edits, "double_click_edits");

    if let Some(list) = table.get("launch_profiles") {
        match list.as_array() {
            Some(list) => {
                s.launch_profiles = list
                    .iter()
                    .filter_map(|value| {
                        deserialize::<LaunchProfileToml>(value, "a launch profile", &problems)
                    })
                    .filter_map(|profile| profile.into_profile(&problems))
                    .collect();
            }
            None => problems.add("launch_profiles ignored: not a list".to_owned()),
        }
    }

    s.events = entries::<EventToml>(&table, "events", &problems)
        .map(|(name, event)| {
            let event = event.into_event(&name, &problems);
            (name, event)
        })
        .collect();

    Ok((s, problems.0.into_inner()))
}

/// Writes a settings file.
pub fn render(s: &Settings) -> String {
    let file = FileToml {
        version: VERSION,
        general: GeneralToml {
            update_interval_s: s.update_interval_s,
            clock_levels_interval_s: s.clock_levels_interval_s,
            events_enabled: s.events_tracking,
        },
        window: WindowToml {
            close_to_tray: s.close_to_tray,
            minimize_to_tray: s.minimize_to_tray,
            start_minimized: s.start_minimized,
        },
        fan: FanToml {
            profile: &s.fan_profile_name,
            hysteresis_c: s.temperature_hysteresis_c,
        },
        fan_profiles: s
            .fan_profiles
            .iter()
            .map(|(name, curve)| {
                let points = curve.points().iter().map(|p| [p.temp_c, p.percent]);
                (name.as_str(), points.collect())
            })
            .collect(),
        launch: LaunchToml {
            with_system_env: s.launch_with_system_env,
            double_click_edits: s.launch_double_click_edits,
        },
        launch_profiles: s
            .launch_profiles
            .iter()
            .map(LaunchProfileToml::from_profile)
            .collect(),
        events: s
            .events
            .iter()
            .map(|(name, event)| (name.as_str(), EventToml::from_event(event)))
            .collect(),
    };
    match toml::to_string(&file) {
        Ok(text) => format!("{HEADER}{text}"),
        // Only plain strings, numbers and booleans: serializing cannot fail.
        Err(err) => {
            log::error!("cannot write the settings: {err}");
            HEADER.to_owned()
        }
    }
}

/// What was ignored in the file.
#[derive(Default)]
struct Problems(RefCell<Vec<String>>);

impl Problems {
    fn add(&self, message: String) {
        log::warn!("settings: {message}");
        self.0.borrow_mut().push(message);
    }
}

/// A table of the file, to read values one by one.
struct Section<'a> {
    name: &'a str,
    table: Option<&'a toml::Table>,
    problems: &'a Problems,
}

impl<'a> Section<'a> {
    fn new(file: &'a toml::Table, name: &'a str, problems: &'a Problems) -> Self {
        let table = file.get(name).and_then(|value| {
            let table = value.as_table();
            if table.is_none() {
                problems.add(format!("[{name}] ignored: not a table"));
            }
            table
        });
        Self {
            name,
            table,
            problems,
        }
    }

    /// The value of `key`, `None` (reported) when it has the wrong type.
    fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let value = self.table?.get(key)?;
        deserialize(value, &format!("{}.{key}", self.name), self.problems)
    }

    fn set<T: DeserializeOwned>(&self, slot: &mut T, key: &str) {
        if let Some(value) = self.get(key) {
            *slot = value;
        }
    }

    fn ignore(&self, key: &str, value: impl std::fmt::Display) {
        self.problems.add(format!(
            "{}.{key} = {value} ignored: out of range",
            self.name
        ));
    }
}

fn deserialize<T: DeserializeOwned>(
    value: &toml::Value,
    what: &str,
    problems: &Problems,
) -> Option<T> {
    value
        .clone()
        .try_into()
        .inspect_err(|err: &toml::de::Error| {
            problems.add(format!("{what} ignored: {}", err.message()));
        })
        .ok()
}

/// The entries of the table `name` that are valid `T`s.
fn entries<'a, T: DeserializeOwned>(
    file: &'a toml::Table,
    name: &'a str,
    problems: &'a Problems,
) -> impl Iterator<Item = (String, T)> + 'a {
    let section = Section::new(file, name, problems);
    section
        .table
        .into_iter()
        .flatten()
        .filter_map(move |(key, value)| {
            let value = deserialize(value, &format!("{name}.{key:?}"), problems)?;
            Some((key.clone(), value))
        })
}

#[derive(Serialize)]
struct FileToml<'a> {
    version: u32,
    general: GeneralToml,
    window: WindowToml,
    fan: FanToml<'a>,
    fan_profiles: BTreeMap<&'a str, Vec<[u32; 2]>>,
    launch: LaunchToml,
    // Left out when empty: TOML would write `launch_profiles = []` at the top of the file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    launch_profiles: Vec<LaunchProfileToml>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    events: BTreeMap<&'a str, EventToml>,
}

#[derive(Serialize)]
struct GeneralToml {
    update_interval_s: f64,
    clock_levels_interval_s: f64,
    events_enabled: bool,
}

#[derive(Serialize)]
struct WindowToml {
    close_to_tray: bool,
    minimize_to_tray: bool,
    start_minimized: bool,
}

#[derive(Serialize)]
struct FanToml<'a> {
    profile: &'a str,
    hysteresis_c: u32,
}

#[derive(Serialize)]
struct LaunchToml {
    with_system_env: bool,
    double_click_edits: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct LaunchProfileToml {
    name: String,
    binary: String,
    arguments: String,
    /// `NAME=value`
    env: Vec<String>,
    log_file: String,
    log_file_append_date: bool,
}

impl LaunchProfileToml {
    fn from_profile(p: &LaunchProfile) -> Self {
        Self {
            name: p.name.clone(),
            binary: p.binary.clone(),
            arguments: p.arguments.clone(),
            env: p
                .env
                .iter()
                .map(|var| format!("{}={}", var.name, var.value))
                .collect(),
            log_file: p.log_file.clone(),
            log_file_append_date: p.log_file_append_date,
        }
    }

    /// `None` (reported) without a name or a program.
    fn into_profile(self, problems: &Problems) -> Option<LaunchProfile> {
        if self.name.is_empty() || self.binary.is_empty() {
            problems.add(format!(
                "launch profile {:?} skipped: no name or program",
                self.name
            ));
            return None;
        }
        let name = &self.name;
        let env = self
            .env
            .iter()
            .filter_map(|var| match var.split_once('=') {
                Some((key, value)) if is_valid_env_name(key) => Some(EnvVar::new(key, value)),
                _ => {
                    problems.add(format!(
                        "launch profile {name:?}: variable {var:?} ignored, not NAME=value"
                    ));
                    None
                }
            })
            .collect();
        Some(LaunchProfile {
            env,
            name: self.name,
            binary: self.binary,
            arguments: self.arguments,
            log_file: self.log_file,
            log_file_append_date: self.log_file_append_date,
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum TriggerToml {
    #[default]
    Temperature,
    Binary,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum FanActionToml {
    #[default]
    NoChange,
    Auto,
    Fixed,
    Profile,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct EventToml {
    enabled: bool,
    trigger: TriggerToml,
    temperature_c: u32,
    binary: String,
    power_profile: Option<u32>,
    power_level: Option<String>,
    fan: FanActionToml,
    fan_percent: u32,
    fan_profile: String,
}

impl Default for EventToml {
    fn default() -> Self {
        Self::from_event(&Event::default())
    }
}

impl EventToml {
    fn from_event(e: &Event) -> Self {
        Self {
            enabled: e.enabled,
            trigger: match e.trigger {
                Trigger::Temperature => TriggerToml::Temperature,
                Trigger::Binary => TriggerToml::Binary,
            },
            temperature_c: e.temperature_c,
            binary: e.binary.clone(),
            power_profile: e.power_profile,
            power_level: e.power_level.map(|level| level.as_str().to_owned()),
            fan: match e.fan {
                FanAction::NoChange => FanActionToml::NoChange,
                FanAction::Auto => FanActionToml::Auto,
                FanAction::Fixed => FanActionToml::Fixed,
                FanAction::Profile => FanActionToml::Profile,
            },
            fan_percent: e.fan_percent,
            fan_profile: e.fan_profile.clone(),
        }
    }

    fn into_event(self, name: &str, problems: &Problems) -> Event {
        let clamp = |what: &str, value: u32, max: u32| {
            if value > max {
                problems.add(format!(
                    "event {name:?}: {what} {value} is above {max}, {max} is used"
                ));
            }
            value.min(max)
        };
        Event {
            enabled: self.enabled,
            trigger: match self.trigger {
                TriggerToml::Temperature => Trigger::Temperature,
                TriggerToml::Binary => Trigger::Binary,
            },
            temperature_c: clamp("temperature", self.temperature_c, MAX_TEMPERATURE_C),
            binary: self.binary,
            power_profile: self.power_profile,
            power_level: self.power_level.and_then(|level| {
                level
                    .parse()
                    .inspect_err(|_| {
                        problems.add(format!("event {name:?}: unknown power level {level:?}"));
                    })
                    .ok()
            }),
            fan: match self.fan {
                FanActionToml::NoChange => FanAction::NoChange,
                FanActionToml::Auto => FanAction::Auto,
                FanActionToml::Fixed => FanAction::Fixed,
                FanActionToml::Profile => FanAction::Profile,
            },
            fan_percent: clamp("fan speed", self.fan_percent, 100),
            fan_profile: self.fan_profile,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::PowerLevel;

    fn full() -> Settings {
        let mut s = Settings {
            fan_profile_name: "quiet & cool".to_owned(),
            temperature_hysteresis_c: 4,
            update_interval_s: 0.5,
            clock_levels_interval_s: 2.0,
            launch_with_system_env: false,
            launch_double_click_edits: true,
            events_tracking: true,
            close_to_tray: true,
            minimize_to_tray: true,
            start_minimized: true,
            ..Settings::default()
        };
        s.fan_profiles.insert(
            "quiet & cool".to_owned(),
            FanCurve::new(vec![FanPoint::new(40, 20), FanPoint::new(80, 70)]).unwrap(),
        );
        s.launch_profiles.push(LaunchProfile {
            name: "wine \"x\"".to_owned(),
            binary: "/usr/bin/wine".to_owned(),
            arguments: r#""C:\Program Files\x.exe" -a"#.to_owned(),
            env: vec![
                EnvVar::new("WINEPREFIX", "/home/u/my prefix"),
                EnvVar::new("EMPTY", ""),
                EnvVar::new("EQ", "a=b"),
            ],
            log_file: "/home/u/wine.log".to_owned(),
            log_file_append_date: true,
        });
        s.events.insert(
            "game".to_owned(),
            Event {
                trigger: Trigger::Binary,
                binary: "game.x86_64".to_owned(),
                power_profile: Some(1),
                power_level: Some(PowerLevel::High),
                fan: FanAction::Profile,
                fan_profile: "quiet & cool".to_owned(),
                ..Event::default()
            },
        );
        s.events.insert(
            "hot".to_owned(),
            Event {
                enabled: false,
                temperature_c: 75,
                fan: FanAction::Fixed,
                fan_percent: 85,
                ..Event::default()
            },
        );
        s
    }

    #[test]
    fn round_trip() {
        for settings in [Settings::default(), full()] {
            let text = render(&settings);
            assert_eq!(parse(&text).unwrap(), (settings, Vec::new()), "{text}");
        }
    }

    #[test]
    fn layout() {
        let text = render(&full());
        assert!(text.starts_with(HEADER), "{text}");
        for expected in [
            "\nversion = 1\n",
            "\n[general]\nupdate_interval_s = 0.5\n",
            "\n[fan]\nprofile = \"quiet & cool\"\nhysteresis_c = 4\n",
            "\n\"quiet & cool\" = [[40, 20], [80, 70]]\n",
            "\nenv = [\"WINEPREFIX=/home/u/my prefix\", \"EMPTY=\", \"EQ=a=b\"]\n",
            "\n[events.game]\nenabled = true\ntrigger = \"binary\"\n",
            "\npower_level = \"high\"\nfan = \"profile\"\n",
        ] {
            assert!(text.contains(expected), "{expected:?} in\n{text}");
        }
        // Unset options are left out.
        let hot = &text[text.find("[events.hot]").unwrap()..];
        assert!(!hot.contains("power_"), "{hot}");

        // So are empty lists.
        let text = render(&Settings::default());
        assert!(
            !text.contains("launch_profiles") && !text.contains("events]"),
            "{text}"
        );
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse("").unwrap(), (Settings::default(), Vec::new()));
    }

    #[test]
    fn bad_values_are_skipped() {
        let (s, problems) = parse(
            r#"
            window = 3

            [general]
            update_interval_s = 0.01
            clock_levels_interval_s = "fast"
            events_enabled = true

            [fan]
            profile = "mine"
            hysteresis_c = 50

            [fan_profiles]
            mine = [[30, 10], [90, 100]]
            hot = [[30, 150]]
            float = [[30.5, 10]]
            dup = [[30, 10], [30, 20]]

            [[launch_profiles]]
            name = "ok"
            binary = "/bin/true"
            env = ["A=1", "not a var", "B C=2"]

            [[launch_profiles]]
            name = "no program"

            [[launch_profiles]]
            name = 7

            [events.a]
            temperature_c = 500
            fan_percent = 120
            power_level = "turbo"

            [events.b]
            trigger = "sound"
            "#,
        )
        .unwrap();

        let defaults = Settings::default();
        assert_eq!(s.update_interval_s, defaults.update_interval_s);
        assert_eq!(s.clock_levels_interval_s, defaults.clock_levels_interval_s);
        assert!(s.events_tracking);
        assert!(!s.close_to_tray);
        assert_eq!(s.temperature_hysteresis_c, 0);
        assert_eq!(s.fan_profiles.keys().collect::<Vec<_>>(), ["mine"]);
        assert_eq!(s.current_fan_profile().0, "mine");
        assert_eq!(s.launch_profiles.len(), 1);
        assert_eq!(s.launch_profiles[0].env, [EnvVar::new("A", "1")]);
        assert_eq!(s.events.keys().collect::<Vec<_>>(), ["a"]);
        let a = &s.events["a"];
        assert_eq!(
            (a.temperature_c, a.fan_percent, a.power_level),
            (MAX_TEMPERATURE_C, 100, None)
        );

        // Each is reported.
        assert_eq!(problems.len(), 15, "{problems:#?}");
        for expected in [
            "general.update_interval_s = 0.01 ignored: out of range",
            "[window] ignored: not a table",
            "fan.hysteresis_c = 50 ignored: out of range",
            "launch profile \"ok\": variable \"not a var\" ignored, not NAME=value",
            "launch profile \"no program\" skipped: no name or program",
            "event \"a\": unknown power level \"turbo\"",
        ] {
            assert!(
                problems.iter().any(|p| p == expected),
                "{expected:?} in {problems:#?}"
            );
        }
    }

    #[test]
    fn unreadable_files() {
        assert!(matches!(parse("[fan"), Err(ParseError::Syntax(_))));
        assert!(matches!(
            parse("version = 2"),
            Err(ParseError::NewerVersion(2))
        ));
    }
}
