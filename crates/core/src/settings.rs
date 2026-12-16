//! Settings of the C++ version, read from `~/.config/radeon-profile/`.
//!
//! The C++ GUI keeps its options in `radeon-profile-settings` (Qt's INI format) and its fan
//! profiles, events and plots in `radeon-profile-auxstuff` (XML). Older versions used
//! `~/.radeon-profile-settings` and `~/.radeon-profile-auxstuff`; like the C++ code, those
//! are read when the new settings file does not exist.
//!
//! Missing or malformed files and entries fall back to the C++ defaults, with a warning in the
//! log. Saving ([`Settings::save`]) changes only what this crate knows: the fan profiles,
//! launch profiles and events elements of the XML file and a few keys of the INI file. Plots and
//! every other key are kept as they are, so the C++ version keeps working with the same files.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::events::Events;
use crate::fan::{FanCurve, FanPoint};
use crate::launch::{self, LaunchProfile};

mod events_xml;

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
        let (xdg, home) = Self::user_dirs();
        Self::resolve(xdg, home)
    }

    /// Where settings are saved: always the current location, never the legacy files (as in
    /// the C++ version).
    pub fn for_user_writing() -> Option<Self> {
        let (xdg, home) = Self::user_dirs();
        let config = xdg.or_else(|| home.map(|h| h.join(".config")))?;
        Some(Self::in_dir(&config.join("radeon-profile")))
    }

    fn user_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
        let var = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        (var("XDG_CONFIG_HOME"), var("HOME"))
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
    /// How often the Info tab reads the clock levels, in seconds (`clockLevelsInterval`, a key
    /// of the Rust version only: the C++ version ignores it).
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
    /// Minimizing the window hides it in the system tray (`minimizeToTray`). Kept for the C++
    /// version; the Rust window does not do it.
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
            if let Ok(profiles) = launch::xml::parse(&text) {
                settings.launch_profiles = profiles;
            }
            if let Ok(events) = events_xml::parse_events(&text) {
                settings.events = events;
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

    /// Saves the fan profiles, the selected profile, the hysteresis and the events to `to`, keeping
    /// everything else of the files in `from` (normally the same paths, or the legacy files the
    /// settings were read from).
    pub fn save(&self, from: &ConfigPaths, to: &ConfigPaths) -> Result<()> {
        if let Some(dir) = to.settings.parent() {
            std::fs::create_dir_all(dir).map_err(|err| Error::io(dir, err))?;
        }

        let aux = read_file(&from.aux_stuff).unwrap_or_default();
        let aux = replace_fan_profiles(&aux, &self.fan_profiles);
        let aux = launch::xml::replace(&aux, &self.launch_profiles);
        let aux = replace_element(&aux, "RPEvents", |indent| {
            events_xml::events_xml(&self.events, indent)
        });
        write_atomically(&to.aux_stuff, &aux)?;

        let ini = read_file(&from.settings).unwrap_or_default();
        let ini = set_ini_values(
            &ini,
            &[
                ("fanProfileName", self.fan_profile_name.as_str()),
                (
                    "temperatureHysteresis",
                    &self.temperature_hysteresis_c.to_string(),
                ),
                (
                    "appendSysEnv",
                    if self.launch_with_system_env {
                        "true"
                    } else {
                        "false"
                    },
                ),
                (
                    "execDbcAction",
                    if self.launch_double_click_edits {
                        "1"
                    } else {
                        "0"
                    },
                ),
                ("eventsTracking", bool_ini(self.events_tracking)),
                (
                    "clockLevelsInterval",
                    &self.clock_levels_interval_s.to_string(),
                ),
                ("closeToTray", bool_ini(self.close_to_tray)),
                ("minimizeToTray", bool_ini(self.minimize_to_tray)),
                ("startMinimized", bool_ini(self.start_minimized)),
            ],
        );
        write_atomically(&to.settings, &ini)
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
        match get("appendSysEnv") {
            Some("true") => self.launch_with_system_env = true,
            Some("false") => self.launch_with_system_env = false,
            Some(value) => log::warn!("ignoring appendSysEnv={value:?}"),
            None => {}
        }
        match get("execDbcAction") {
            Some("0") => self.launch_double_click_edits = false,
            Some("1") => self.launch_double_click_edits = true,
            Some(value) => log::warn!("ignoring execDbcAction={value:?}"),
            None => {}
        }
        if let Some(value) = get("eventsTracking") {
            self.events_tracking = value == "true";
        }
        for (key, slot) in [
            ("closeToTray", &mut self.close_to_tray),
            ("minimizeToTray", &mut self.minimize_to_tray),
            ("startMinimized", &mut self.start_minimized),
        ] {
            match get(key) {
                Some("true") => *slot = true,
                Some("false") => *slot = false,
                Some(value) => log::warn!("ignoring {key}={value:?}"),
                None => {}
            }
        }
        for (key, slot) in [
            ("updateInterval", &mut self.update_interval_s),
            ("clockLevelsInterval", &mut self.clock_levels_interval_s),
        ] {
            if let Some(value) = get(key) {
                match value.parse::<f64>() {
                    Ok(s) if (0.1..=3600.0).contains(&s) => *slot = s,
                    _ => log::warn!("ignoring {key}={value:?}"),
                }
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

/// Writes `contents` to a temporary file next to `path`, then renames it over `path`, so a
/// crash never leaves a half-written file. The directory is the user's own, not a shared one.
fn write_atomically(path: &Path, contents: &str) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);

    let mut file = std::fs::File::create(&tmp).map_err(|err| Error::io(&tmp, err))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|err| Error::io(&tmp, err))?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|err| Error::io(path, err))
}

/// The `<FanProfiles>` element, indented like `QXmlStreamWriter` does in the C++ version.
fn fan_profiles_xml(profiles: &BTreeMap<String, FanCurve>, indent: &str) -> String {
    let mut out = String::from("<FanProfiles>\n");
    for (name, curve) in profiles {
        let _ = writeln!(
            out,
            "{indent}    <fanProfile name=\"{}\">",
            escape_xml(name)
        );
        for p in curve.points() {
            let _ = writeln!(
                out,
                "{indent}        <step temperature=\"{}\" speed=\"{}\"/>",
                p.temp_c, p.percent
            );
        }
        let _ = writeln!(out, "{indent}    </fanProfile>");
    }
    let _ = write!(out, "{indent}</FanProfiles>");
    out
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// `QSettings` writes booleans as words.
fn bool_ini(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Replaces the `<FanProfiles>` element of an auxstuff document, keeping the rest byte for
/// byte. Adds it when missing; starts a new document when `xml` is empty or malformed.
fn replace_fan_profiles(xml: &str, profiles: &BTreeMap<String, FanCurve>) -> String {
    replace_element(xml, "FanProfiles", |indent| {
        fan_profiles_xml(profiles, indent)
    })
}

/// Replaces the child element `tag` of the root of an auxstuff document with `render(indent)`,
/// keeping the rest byte for byte. Adds it when missing; starts a new document when `xml` is
/// empty or malformed.
fn replace_element(xml: &str, tag: &str, render: impl Fn(&str) -> String) -> String {
    let fresh = || {
        format!(
            "<?xml version=\"1.0\"?>\n<auxStuff>\n    {}\n</auxStuff>\n",
            render("    ")
        )
    };
    let doc = match roxmltree::Document::parse(xml) {
        Ok(doc) => doc,
        Err(err) => {
            if !xml.trim().is_empty() {
                log::warn!("replacing a malformed auxstuff file: {err}");
            }
            return fresh();
        }
    };
    let root = doc.root_element();

    if let Some(node) = root.children().find(|n| n.has_tag_name(tag)) {
        let range = node.range();
        let indent = line_indent(xml, range.start);
        return format!(
            "{}{}{}",
            &xml[..range.start],
            render(indent),
            &xml[range.end..]
        );
    }

    // No such element: insert it before the closing tag of the root.
    match xml[..root.range().end].rfind("</") {
        Some(close) if root.has_children() => {
            format!("{}    {}\n{}", &xml[..close], render("    "), &xml[close..])
        }
        _ => fresh(),
    }
}

/// The spaces before `pos` on its line.
fn line_indent(text: &str, pos: usize) -> &str {
    let line_start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line_start..pos];
    if before.chars().all(|c| c == ' ' || c == '\t') {
        before
    } else {
        ""
    }
}

/// Sets keys of the `[General]` section of a `QSettings` INI file, keeping the other lines.
fn set_ini_values(ini: &str, values: &[(&str, &str)]) -> String {
    let mut lines: Vec<String> = ini.lines().map(str::to_owned).collect();
    let general = lines
        .iter()
        .position(|l| l.trim() == "[General]")
        .unwrap_or_else(|| {
            lines.insert(0, "[General]".to_owned());
            0
        });
    let section_end = lines[general + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| general + 1 + i);

    let mut insert_at = section_end;
    // Keep a blank line before the next section, if there was one.
    while insert_at > general + 1 && lines[insert_at - 1].trim().is_empty() {
        insert_at -= 1;
    }
    for (key, value) in values {
        let line = format!("{key}={}", escape_ini(value));
        let existing = lines[general + 1..insert_at]
            .iter()
            .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == *key));
        match existing {
            Some(i) => lines[general + 1 + i] = line,
            None => {
                lines.insert(insert_at, line);
                insert_at += 1;
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Escapes a value like `QSettings`: quotes when needed, backslash escapes, and `\xHHHH` for
/// characters outside printable ASCII.
fn escape_ini(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.starts_with(' ')
        || value.ends_with(' ')
        || value.contains([';', ',', '=', '"']);
    let mut out = String::new();
    if needs_quotes {
        out.push('"');
    }
    // After a `\x` escape, a hex digit would be read as part of it: escape it too.
    let mut after_hex_escape = false;
    for c in value.chars() {
        let escape_hex = after_hex_escape && c.is_ascii_hexdigit();
        after_hex_escape = false;
        match c {
            c if escape_hex => {
                let _ = write!(out, "\\x{:04x}", u32::from(c));
                after_hex_escape = true;
            }
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            ' '..='~' => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\x{unit:04x}");
                }
                after_hex_escape = true;
            }
        }
    }
    if needs_quotes {
        out.push('"');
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
    fn ini_escaping_round_trips() {
        for value in [
            "default",
            "quiet & cool",
            "a, b; c=d",
            " padded ",
            "",
            "caf\u{e9}1",
            r#"back\slash "quote""#,
            "\u{1f600} fan",
        ] {
            assert_eq!(unescape_ini(&escape_ini(value)), value, "{value:?}");
        }
        assert_eq!(escape_ini("default"), "default");
        assert_eq!(escape_ini("caf\u{e9}1"), r"caf\x00e9\x0031");
    }

    #[test]
    fn ini_update_keeps_other_lines() {
        let ini = "[General]\nb=1\nfanProfileName=old\n\n[Other]\nfanProfileName=keep\n";
        assert_eq!(
            set_ini_values(ini, &[("fanProfileName", "new"), ("added", "x")]),
            "[General]\nb=1\nfanProfileName=new\nadded=x\n\n[Other]\nfanProfileName=keep\n"
        );
        assert_eq!(set_ini_values("", &[("a", "1")]), "[General]\na=1\n");
    }

    #[test]
    fn fan_profiles_are_replaced_in_place() {
        let mut profiles = BTreeMap::new();
        profiles.insert("a<b".to_owned(), curve(&[(40, 20), (80, 100)]));
        let out = replace_fan_profiles(AUX_STUFF, &profiles);

        // Everything outside the element is unchanged.
        let start = AUX_STUFF.find("<FanProfiles>").unwrap();
        let end = AUX_STUFF.find("</FanProfiles>").unwrap() + "</FanProfiles>".len();
        assert!(out.starts_with(&AUX_STUFF[..start]));
        assert!(out.ends_with(&AUX_STUFF[end..]));
        assert!(out.contains(
            "    <FanProfiles>\n        <fanProfile name=\"a&lt;b\">\n            \
             <step temperature=\"40\" speed=\"20\"/>\n"
        ));
        assert_eq!(parse_fan_profiles(&out).unwrap(), profiles);

        // Added when missing, and a new document when there is none.
        let out = replace_fan_profiles("<auxStuff>\n    <Plots/>\n</auxStuff>\n", &profiles);
        assert!(out.contains("<Plots/>"));
        assert_eq!(parse_fan_profiles(&out).unwrap(), profiles);
        for empty in ["", "not xml", "<auxStuff/>"] {
            assert_eq!(
                parse_fan_profiles(&replace_fan_profiles(empty, &profiles)).unwrap(),
                profiles
            );
        }
    }

    #[test]
    fn save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let from = ConfigPaths::in_dir(dir.path());
        std::fs::write(&from.settings, SETTINGS).unwrap();
        std::fs::write(&from.aux_stuff, AUX_STUFF).unwrap();

        let mut settings = Settings::load(&from);
        settings
            .fan_profiles
            .insert("new".to_owned(), curve(&[(30, 10), (90, 90)]));
        settings.fan_profile_name = "new".to_owned();
        settings.temperature_hysteresis_c = 5;
        settings.launch_profiles.push(LaunchProfile {
            name: "gears".to_owned(),
            binary: "/usr/bin/glxgears".to_owned(),
            arguments: "-info".to_owned(),
            env: vec![launch::EnvVar::new("vblank_mode", "0")],
            log_file: String::new(),
            log_file_append_date: true,
        });
        settings.launch_with_system_env = false;
        settings.launch_double_click_edits = true;

        let to = ConfigPaths::in_dir(&dir.path().join("sub"));
        settings.save(&from, &to).unwrap();
        let loaded = Settings::load(&to);
        assert_eq!(loaded.fan_profiles, settings.fan_profiles);
        assert_eq!(loaded.fan_profile_name, "new");
        assert_eq!(loaded.temperature_hysteresis_c, 5);
        assert_eq!(loaded.update_interval_s, 0.5);
        assert_eq!(loaded.launch_profiles, settings.launch_profiles);
        assert!(!loaded.launch_with_system_env);
        assert!(loaded.launch_double_click_edits);

        let ini = std::fs::read_to_string(&to.settings).unwrap();
        assert!(ini.contains("windowGeometry=@Rect(406 263 960 600)"));
        let aux = std::fs::read_to_string(&to.aux_stuff).unwrap();
        assert!(aux.contains("<RPEvents/>") && aux.contains("<Plots/>"));
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("sub"))
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".new"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn tray_options() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(
            &paths.settings,
            "[General]\ncloseToTray=true\nminimizeToTray=false\nstartMinimized=bogus\nzzz=1\n",
        )
        .unwrap();

        let mut settings = Settings::load(&paths);
        assert!(settings.close_to_tray);
        assert!(!settings.minimize_to_tray);
        assert!(!settings.start_minimized);

        settings.close_to_tray = false;
        settings.start_minimized = true;
        settings.save(&paths, &paths).unwrap();
        let ini = std::fs::read_to_string(&paths.settings).unwrap();
        assert!(ini.contains("closeToTray=false\n"), "{ini}");
        assert!(ini.contains("startMinimized=true\n"), "{ini}");
        assert!(ini.contains("zzz=1\n"), "{ini}");
        assert!(ini.contains("clockLevelsInterval=3\n"), "{ini}");
        let loaded = Settings::load(&paths);
        assert!(!loaded.close_to_tray);
        assert!(loaded.start_minimized);

        std::fs::write(&paths.settings, "[General]\nclockLevelsInterval=0.5\n").unwrap();
        assert_eq!(Settings::load(&paths).clock_levels_interval_s, 0.5);
        std::fs::write(&paths.settings, "[General]\nclockLevelsInterval=0\n").unwrap();
        assert_eq!(Settings::load(&paths).clock_levels_interval_s, 3.0);
    }

    #[test]
    fn launch_profiles_and_events_are_saved_together() {
        use crate::events::{Event, Trigger};
        use crate::launch::EnvVar;

        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(&paths.aux_stuff, AUX_STUFF).unwrap();

        let mut settings = Settings::load(&paths);
        settings.launch_profiles.push(LaunchProfile {
            name: "hud".to_owned(),
            binary: "/usr/bin/glxgears".to_owned(),
            env: vec![EnvVar::new("GALLIUM_HUD", "fps")],
            ..LaunchProfile::default()
        });
        settings.events.insert(
            "gears".to_owned(),
            Event {
                trigger: Trigger::Binary,
                binary: "glxgears".to_owned(),
                ..Event::default()
            },
        );
        settings.save(&paths, &paths).unwrap();
        // Saving twice must not add a second copy of either element.
        Settings::load(&paths).save(&paths, &paths).unwrap();

        let aux = std::fs::read_to_string(&paths.aux_stuff).unwrap();
        for element in ["<ExecProfiles>", "<RPEvents>", "<FanProfiles>", "<Plots/>"] {
            assert_eq!(aux.matches(element).count(), 1, "{element} in {aux}");
        }
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.launch_profiles, settings.launch_profiles);
        assert_eq!(loaded.events, settings.events);
        assert_eq!(loaded.fan_profiles, settings.fan_profiles);
    }

    #[test]
    fn events_are_saved_in_place() {
        use crate::PowerLevel;
        use crate::events::{Event, FanAction, Trigger};

        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::in_dir(dir.path());
        std::fs::write(&paths.settings, "[General]\neventsTracking=true\n").unwrap();
        std::fs::write(&paths.aux_stuff, AUX_STUFF).unwrap();

        let mut settings = Settings::load(&paths);
        assert!(settings.events_tracking);
        assert!(settings.events.is_empty());
        settings.events.insert(
            "game".to_owned(),
            Event {
                trigger: Trigger::Binary,
                binary: "game.x86_64".to_owned(),
                power_level: Some(PowerLevel::High),
                fan: FanAction::Fixed,
                fan_percent: 70,
                ..Event::default()
            },
        );
        settings.events_tracking = false;
        settings.save(&paths, &paths).unwrap();

        let aux = std::fs::read_to_string(&paths.aux_stuff).unwrap();
        assert!(aux.starts_with(
            "<?xml version=\"1.0\"?>\n<auxStuff>\n    <RPEvents>\n        <rpevent name=\"game\""
        ));
        // The order of the C++ version: events, launch profiles, fan profiles.
        let events = aux.find("</RPEvents>").unwrap();
        let launch = aux.find("<ExecProfiles").unwrap();
        let fans = aux.find("<FanProfiles>").unwrap();
        assert!(events < launch && launch < fans, "{aux}");
        assert!(aux.contains("<Plots/>"));
        let loaded = Settings::load(&paths);
        assert_eq!(loaded.events, settings.events);
        assert!(!loaded.events_tracking);
        assert_eq!(loaded.fan_profiles, settings.fan_profiles);

        // Removing every event leaves an empty element, as the C++ version writes it.
        settings.events.clear();
        settings.save(&paths, &paths).unwrap();
        let aux = std::fs::read_to_string(&paths.aux_stuff).unwrap();
        assert!(aux.contains("\n    <RPEvents/>\n"));

        // A file without the element gets one.
        let out = replace_element(
            "<auxStuff>\n    <Plots/>\n</auxStuff>\n",
            "RPEvents",
            |_| "<RPEvents/>".to_owned(),
        );
        assert_eq!(
            out,
            "<auxStuff>\n    <Plots/>\n    <RPEvents/>\n</auxStuff>\n"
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
