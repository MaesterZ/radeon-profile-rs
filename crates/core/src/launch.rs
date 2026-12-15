//! Launch profiles: a program to start with its arguments and a set of environment variables,
//! such as `GALLIUM_HUD=fps` or `vblank_mode=0` (the "Exec" tab of the C++ version).
//!
//! The C++ version stores them in `radeon-profile-auxstuff` as `<execProfile>` elements whose
//! attributes are plain strings: the arguments as one command line and the environment as
//! `NAME=value` pairs separated by spaces. Both are kept as strings in that format, and parsed
//! here, so the files stay readable by both versions.
//!
//! While a profile runs, the GUI can log the GPU readings to a file, one line per refresh, in
//! the format of the C++ version ([`log_header`], [`log_line`]).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::readings::Readings;

/// One launch profile, as stored by the C++ version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchProfile {
    /// Shown in the list (`name`).
    pub name: String,
    /// Path of the program (`binary`).
    pub binary: String,
    /// Command line arguments, quoted like Qt does (`binaryParams`, see [`split_arguments`]).
    pub arguments: String,
    /// Environment variables set for the program (`envSettings`).
    pub env: Vec<EnvVar>,
    /// File the GPU readings are logged to while the program runs; empty for no log
    /// (`logFile`). A relative path is taken from the data directory ([`data_dir`]).
    pub log_file: String,
    /// Add the date and time of the launch to the name of the log file (`logFileDateAppend`).
    pub log_file_append_date: bool,
}

/// An environment variable of a profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

impl EnvVar {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// Whether `name` can be the name of an environment variable: not empty, and no `=`,
/// whitespace, quote or NUL (which could not be stored or passed to the program).
pub fn is_valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c == '=' || c == '"' || c == '\0' || c.is_whitespace())
}

impl LaunchProfile {
    /// Checks what the program cannot run without. Returns the reason when it is not valid.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("the profile name cannot be empty".to_owned());
        }
        if self.binary.trim().is_empty() {
            return Err("no program is selected".to_owned());
        }
        for var in &self.env {
            if !is_valid_env_name(&var.name) {
                return Err(format!("invalid environment variable name {:?}", var.name));
            }
            if var.value.contains('\0') {
                return Err(format!("the value of {} contains a NUL byte", var.name));
            }
        }
        if self.arguments.contains('\0') || self.binary.contains('\0') {
            return Err("the command contains a NUL byte".to_owned());
        }
        Ok(())
    }

    /// The arguments, split like the C++ version did ([`split_arguments`]).
    pub fn argument_list(&self) -> Vec<String> {
        split_arguments(&self.arguments)
    }

    /// The environment in the format of the `envSettings` attribute.
    pub fn env_settings(&self) -> String {
        format_env(&self.env)
    }

    /// The log file for a launch at `timestamp` (such as `2026-12-15_10-30-00`), or `None`
    /// when the profile does not log. A relative path is taken from `data_dir`.
    pub fn log_path(&self, timestamp: &str, data_dir: Option<&Path>) -> Option<PathBuf> {
        let file = self.log_file.trim();
        if file.is_empty() {
            return None;
        }
        let mut file = file.to_owned();
        if self.log_file_append_date {
            file.push('_');
            file.push_str(timestamp);
        }
        let path = PathBuf::from(file);
        if path.is_absolute() {
            Some(path)
        } else {
            data_dir.map(|dir| dir.join(path))
        }
    }

    /// The value of the variable `name`, if the profile sets it.
    pub fn env_value(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .find(|v| v.name == name)
            .map(|v| v.value.as_str())
    }

    /// Sets `name` to `value`, in place when the variable is already set.
    pub fn set_env(&mut self, name: &str, value: &str) {
        match self.env.iter_mut().find(|v| v.name == name) {
            Some(var) => var.value = value.to_owned(),
            None => self.env.push(EnvVar::new(name, value)),
        }
    }

    /// Removes the variable `name`.
    pub fn remove_env(&mut self, name: &str) {
        self.env.retain(|v| v.name != name);
    }

    /// Sets a variable that takes a list of choices (such as `GALLIUM_HUD=fps,cpu`) to the
    /// choices of `known` that are selected, in the order of `known`. No choice removes it.
    pub fn set_choices(&mut self, known: &KnownVariable, selected: &[&str]) {
        let values: Vec<&str> = known
            .choices()
            .iter()
            .map(String::as_str)
            .filter(|c| selected.contains(c))
            .collect();
        if values.is_empty() {
            self.remove_env(&known.name);
        } else {
            self.set_env(&known.name, &values.join(","));
        }
    }

    /// The choices of a list variable that the profile selects.
    pub fn selected_choices(&self, name: &str) -> Vec<&str> {
        self.env_value(name)
            .map(|value| value.split(',').filter(|v| !v.is_empty()).collect())
            .unwrap_or_default()
    }
}

/// Reads the `envSettings` attribute: `NAME=value` pairs separated by whitespace. A value can
/// be quoted (`NAME="a b"`), with `\"` and `\\` inside the quotes. Entries without `=` or with
/// an invalid name are skipped with a warning.
pub fn parse_env(text: &str) -> Vec<EnvVar> {
    let mut vars = Vec::new();
    for token in split_env_tokens(text) {
        match token.split_once('=') {
            Some((name, value)) if is_valid_env_name(name) => {
                vars.push(EnvVar::new(name, value));
            }
            _ => log::warn!("ignoring environment entry {token:?}"),
        }
    }
    vars
}

fn split_env_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut started = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                started = true;
            }
            '\\' if in_quotes => match chars.next() {
                Some(next @ ('"' | '\\')) => current.push(next),
                Some(next) => {
                    current.push('\\');
                    current.push(next);
                }
                None => current.push('\\'),
            },
            c if c.is_whitespace() && !in_quotes => {
                if started {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        tokens.push(current);
    }
    tokens
}

/// Writes the `envSettings` attribute. Values with whitespace or quotes are quoted.
pub fn format_env(vars: &[EnvVar]) -> String {
    vars.iter()
        .map(|var| {
            let needs_quotes = var
                .value
                .chars()
                .any(|c| c.is_whitespace() || c == '"' || c == '\\');
            if needs_quotes {
                let escaped = var.value.replace('\\', "\\\\").replace('"', "\\\"");
                format!("{}=\"{escaped}\"", var.name)
            } else {
                format!("{}={}", var.name, var.value)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits a command line into arguments like `QProcess::splitCommand`, which the C++ version
/// used: arguments are separated by whitespace, double quotes group words, and three
/// consecutive double quotes give a literal one. No shell is involved: `$`, `*`, `;` and the
/// like are passed as they are.
pub fn split_arguments(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote_count = 0;
    let mut in_quote = false;
    for c in command.chars() {
        if c == '"' {
            quote_count += 1;
            if quote_count == 3 {
                quote_count = 0;
                current.push(c);
            }
            continue;
        }
        if quote_count > 0 {
            if quote_count == 1 {
                in_quote = !in_quote;
            }
            quote_count = 0;
        }
        if !in_quote && c.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// Finds the program `binary`. A path (with a `/`) is returned as it is; a bare name is looked
/// up in the directories of `path` (the `PATH` variable), or in `/usr/bin` like the C++ version
/// when `path` is not set. `None` when no executable file is found.
pub fn resolve_binary(binary: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let binary = binary.trim();
    if binary.is_empty() {
        return None;
    }
    if binary.contains('/') {
        return Some(PathBuf::from(binary));
    }
    let dirs: Vec<PathBuf> = match path {
        Some(path) => std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .collect(),
        None => vec![PathBuf::from("/usr/bin")],
    };
    dirs.into_iter()
        .map(|dir| dir.join(binary))
        .find(|candidate| is_executable(candidate))
}

/// Whether `path` is a file that someone may execute.
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Where the program keeps the files it writes for the user (logs, saved output):
/// `$XDG_DATA_HOME/radeon-profile`, or `~/.local/share/radeon-profile`. `None` when neither
/// variable is set to an absolute path.
pub fn data_dir() -> Option<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    resolve_data_dir(var("XDG_DATA_HOME"), var("HOME"))
}

fn resolve_data_dir(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = xdg_data_home.or_else(|| home.map(|h| h.join(".local/share")))?;
    Some(base.join("radeon-profile"))
}

/// First lines of a GPU log, as in the C++ version: what runs, then the column names.
pub fn log_header(profile: &LaunchProfile) -> [String; 2] {
    [
        format!(
            "Profile: {}; App: {}; Params: {}; Env: {}",
            profile.name,
            profile.binary,
            profile.arguments,
            profile.env_settings()
        ),
        "Date and time; power level; GPU core clk; mem clk; uvd core clk; uvd decoder clk; \
         core voltage (vddc); mem voltage (vddci); temp"
            .to_owned(),
    ]
}

/// One line of a GPU log, with the columns of the C++ version. Values the card does not give
/// through sysfs (the UVD clocks and the memory voltage) are left empty, like the C++ version
/// did for values it could not read.
pub fn log_line(timestamp: &str, r: &Readings) -> String {
    fn opt<T>(value: Option<T>, unit: &str) -> String
    where
        T: std::fmt::Display,
    {
        value.map(|v| format!("{v}{unit}")).unwrap_or_default()
    }
    let temp = r.temp_edge_c.or(r.temp_junction_c);
    [
        timestamp.to_owned(),
        opt(r.power_level.map(|l| l.as_str()), ""),
        opt(r.gpu_clock_mhz, "MHz"),
        opt(r.mem_clock_mhz, "MHz"),
        String::new(),
        String::new(),
        opt(r.gpu_voltage_mv, "mV"),
        String::new(),
        opt(temp, "°C"),
    ]
    .join(";")
}

/// The value a known variable takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownValues {
    /// Any value, typed by the user.
    UserInput,
    /// One or more of these choices, separated by commas.
    Choices(Vec<String>),
}

/// An environment variable from the list shipped with the C++ version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownVariable {
    /// Such as `Mesa` or `Wine`.
    pub group: String,
    pub name: String,
    pub values: KnownValues,
}

impl KnownVariable {
    /// The choices of a list variable; empty for one the user types.
    pub fn choices(&self) -> &[String] {
        match &self.values {
            KnownValues::Choices(choices) => choices,
            KnownValues::UserInput => &[],
        }
    }
}

/// The list of known variables, from the `variables/envVars` file of the C++ version.
pub fn known_variables() -> Vec<KnownVariable> {
    parse_known_variables(include_str!("launch_env_vars.txt"))
}

/// Reads the `envVars` format: `-----Group-----` lines, then `NAME|value#value#...` or
/// `NAME|user_input`.
fn parse_known_variables(text: &str) -> Vec<KnownVariable> {
    let mut group = String::new();
    let mut vars = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("----") {
            group = line.trim_matches('-').to_owned();
            continue;
        }
        let Some((name, values)) = line.split_once('|') else {
            continue;
        };
        let values = if values == "user_input" {
            KnownValues::UserInput
        } else {
            KnownValues::Choices(
                values
                    .split('#')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )
        };
        vars.push(KnownVariable {
            group: group.clone(),
            name: name.to_owned(),
            values,
        });
    }
    vars
}

#[cfg(feature = "settings")]
pub(crate) mod xml {
    //! `<ExecProfiles>` of `radeon-profile-auxstuff`.

    use std::fmt::Write as _;

    use super::{LaunchProfile, format_env, parse_env};

    const ELEMENT: &str = "ExecProfiles";

    /// Reads the `<execProfile>` elements. Profiles without a name or a program are skipped.
    pub(crate) fn parse(xml: &str) -> Result<Vec<LaunchProfile>, roxmltree::Error> {
        let doc = roxmltree::Document::parse(xml)?;
        let mut profiles = Vec::new();
        for node in doc.descendants().filter(|n| n.has_tag_name("execProfile")) {
            let attr = |name| node.attribute(name).unwrap_or_default().to_owned();
            let profile = LaunchProfile {
                name: attr("name"),
                binary: attr("binary"),
                arguments: attr("binaryParams"),
                env: parse_env(&attr("envSettings")),
                log_file: attr("logFile"),
                log_file_append_date: attr("logFileDateAppend").trim() == "1",
            };
            if profile.name.is_empty() || profile.binary.is_empty() {
                log::warn!(
                    "skipping launch profile {:?}: no name or program",
                    profile.name
                );
                continue;
            }
            profiles.push(profile);
        }
        Ok(profiles)
    }

    /// The `<ExecProfiles>` element, as `QXmlStreamWriter` writes it.
    fn element(profiles: &[LaunchProfile], indent: &str) -> String {
        if profiles.is_empty() {
            return format!("<{ELEMENT}/>");
        }
        let mut out = format!("<{ELEMENT}>\n");
        for p in profiles {
            let _ = writeln!(
                out,
                "{indent}    <execProfile name=\"{}\" binary=\"{}\" binaryParams=\"{}\" \
                 envSettings=\"{}\" logFile=\"{}\" logFileDateAppend=\"{}\"/>",
                escape(&p.name),
                escape(&p.binary),
                escape(&p.arguments),
                escape(&format_env(&p.env)),
                escape(&p.log_file),
                u8::from(p.log_file_append_date),
            );
        }
        let _ = write!(out, "{indent}</{ELEMENT}>");
        out
    }

    /// Escapes an attribute value. Line breaks and tabs become character references, or a
    /// reader would turn them into spaces.
    fn escape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\n' => out.push_str("&#10;"),
                '\r' => out.push_str("&#13;"),
                '\t' => out.push_str("&#9;"),
                c => out.push(c),
            }
        }
        out
    }

    /// Replaces the `<ExecProfiles>` element of an auxstuff document, keeping the rest byte for
    /// byte. When missing, it is added before `<FanProfiles>` (the order of the C++ version) or
    /// at the end of the root element.
    pub(crate) fn replace(xml: &str, profiles: &[LaunchProfile]) -> String {
        let fresh = || {
            format!(
                "<?xml version=\"1.0\"?>\n<auxStuff>\n    {}\n</auxStuff>\n",
                element(profiles, "    ")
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

        if let Some(node) = root.children().find(|n| n.has_tag_name(ELEMENT)) {
            let range = node.range();
            return format!(
                "{}{}{}",
                &xml[..range.start],
                element(profiles, indent_before(xml, range.start)),
                &xml[range.end..]
            );
        }
        if let Some(node) = root.children().find(|n| n.has_tag_name("FanProfiles")) {
            let start = node.range().start;
            let indent = indent_before(xml, start);
            return format!(
                "{}{}\n{indent}{}",
                &xml[..start],
                element(profiles, indent),
                &xml[start..]
            );
        }
        match xml[..root.range().end].rfind("</") {
            Some(close) if root.has_children() => format!(
                "{}    {}\n{}",
                &xml[..close],
                element(profiles, "    "),
                &xml[close..]
            ),
            _ => fresh(),
        }
    }

    /// The spaces before `pos` on its line.
    fn indent_before(text: &str, pos: usize) -> &str {
        let line_start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
        let before = &text[line_start..pos];
        if before.chars().all(|c| c == ' ' || c == '\t') {
            before
        } else {
            ""
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::launch::EnvVar;

        const AUX_STUFF: &str = r#"<?xml version="1.0"?>
<auxStuff>
    <RPEvents/>
    <ExecProfiles>
        <execProfile name="glxgears &amp; hud" binary="/usr/bin/glxgears" binaryParams="-info -geometry 640x480" envSettings="GALLIUM_HUD=fps,cpu vblank_mode=0" logFile="/home/u/gears" logFileDateAppend="1"/>
        <execProfile name="wine" binary="/usr/bin/wine" binaryParams="&quot;C:\Program Files\x.exe&quot;" envSettings="WINEPREFIX=&quot;/home/u/my prefix&quot; broken" logFile="" logFileDateAppend="0"/>
        <execProfile name="" binary="/bin/true"/>
    </ExecProfiles>
    <FanProfiles>
        <fanProfile name="default">
            <step temperature="50" speed="10"/>
        </fanProfile>
    </FanProfiles>
</auxStuff>
"#;

        #[test]
        fn reads_profiles_of_the_cpp_version() {
            let profiles = parse(AUX_STUFF).unwrap();
            assert_eq!(profiles.len(), 2);
            assert_eq!(
                profiles[0],
                LaunchProfile {
                    name: "glxgears & hud".to_owned(),
                    binary: "/usr/bin/glxgears".to_owned(),
                    arguments: "-info -geometry 640x480".to_owned(),
                    env: vec![
                        EnvVar::new("GALLIUM_HUD", "fps,cpu"),
                        EnvVar::new("vblank_mode", "0")
                    ],
                    log_file: "/home/u/gears".to_owned(),
                    log_file_append_date: true,
                }
            );
            assert_eq!(
                profiles[1].argument_list(),
                [r"C:\Program Files\x.exe".to_owned()]
            );
            assert_eq!(
                profiles[1].env,
                [EnvVar::new("WINEPREFIX", "/home/u/my prefix")]
            );
            assert!(!profiles[1].log_file_append_date);
        }

        #[test]
        fn replaced_in_place_and_round_trips() {
            let profiles = vec![LaunchProfile {
                name: "a<b>\"c\"".to_owned(),
                binary: "/opt/x y/game".to_owned(),
                arguments: "--a \"b c\"\t--d".to_owned(),
                env: vec![
                    EnvVar::new("A", "1"),
                    EnvVar::new("B", "x \"y\" \\z"),
                    EnvVar::new("C", ""),
                ],
                log_file: "log".to_owned(),
                log_file_append_date: false,
            }];
            let out = replace(AUX_STUFF, &profiles);
            let start = AUX_STUFF.find("<ExecProfiles>").unwrap();
            let end = AUX_STUFF.find("</ExecProfiles>").unwrap() + "</ExecProfiles>".len();
            assert!(out.starts_with(&AUX_STUFF[..start]));
            assert!(out.ends_with(&AUX_STUFF[end..]));
            assert!(out.contains("        <execProfile name=\"a&lt;b&gt;&quot;c&quot;\""));
            assert_eq!(parse(&out).unwrap(), profiles);

            // Added before the fan profiles when missing.
            let without = format!("{}{}", &AUX_STUFF[..start], &AUX_STUFF[end..]);
            let out = replace(&without, &profiles);
            assert_eq!(parse(&out).unwrap(), profiles);
            assert!(out.find("<ExecProfiles>") < out.find("<FanProfiles>"));

            // Empty list, empty or malformed documents.
            assert!(replace(AUX_STUFF, &[]).contains("    <ExecProfiles/>\n    <FanProfiles>"));
            for doc in [
                "",
                "not xml",
                "<auxStuff/>",
                "<auxStuff>\n    <Plots/>\n</auxStuff>",
            ] {
                assert_eq!(
                    parse(&replace(doc, &profiles)).unwrap(),
                    profiles,
                    "{doc:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::PowerLevel;

    #[test]
    fn arguments_split_like_qt() {
        let split = |s| split_arguments(s);
        assert_eq!(split(""), Vec::<String>::new());
        assert_eq!(split("  -a   b "), ["-a", "b"]);
        assert_eq!(split("\"a b\" c"), ["a b", "c"]);
        assert_eq!(split("x\"y z\"w"), ["xy zw"]);
        assert_eq!(split("say \"\"\"hi\"\"\""), ["say", "\"hi\""]);
        assert_eq!(split("a \"\" b"), ["a", "b"]);
        assert_eq!(split("$HOME; rm *"), ["$HOME;", "rm", "*"]);
    }

    #[test]
    fn env_settings_round_trip() {
        let vars = parse_env("A=1  GALLIUM_HUD=fps,cpu X=a=b Q=\"two words\" E= bad =x");
        assert_eq!(
            vars,
            [
                EnvVar::new("A", "1"),
                EnvVar::new("GALLIUM_HUD", "fps,cpu"),
                EnvVar::new("X", "a=b"),
                EnvVar::new("Q", "two words"),
                EnvVar::new("E", ""),
            ]
        );
        assert_eq!(
            format_env(&vars),
            "A=1 GALLIUM_HUD=fps,cpu X=a=b Q=\"two words\" E="
        );
        let tricky = vec![EnvVar::new("P", "C:\\dir \"x\""), EnvVar::new("T", "a\tb")];
        assert_eq!(parse_env(&format_env(&tricky)), tricky);
    }

    #[test]
    fn env_names() {
        assert!(is_valid_env_name("vblank_mode"));
        for bad in ["", "A=B", "A B", "A\"", "A\0"] {
            assert!(!is_valid_env_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn validation() {
        let mut p = LaunchProfile {
            name: "x".to_owned(),
            binary: "/bin/true".to_owned(),
            ..Default::default()
        };
        assert!(p.validate().is_ok());
        p.env.push(EnvVar::new("A B", "1"));
        assert!(p.validate().is_err());
        p.env.clear();
        p.name = " ".to_owned();
        assert!(p.validate().is_err());
    }

    #[test]
    fn choices() {
        let known = known_variables();
        let hud = known.iter().find(|v| v.name == "GALLIUM_HUD").unwrap();
        assert_eq!(hud.group, "Gallium");
        let mut p = LaunchProfile::default();
        p.set_choices(hud, &["cpu", "fps", "unknown"]);
        assert_eq!(p.env_value("GALLIUM_HUD"), Some("fps,cpu"));
        assert_eq!(p.selected_choices("GALLIUM_HUD"), ["fps", "cpu"]);
        // A variable whose name starts like another one is not confused with it.
        p.set_env("GALLIUM_HUD_PERIOD", "0.5");
        p.set_choices(hud, &["fps"]);
        assert_eq!(p.env_settings(), "GALLIUM_HUD=fps GALLIUM_HUD_PERIOD=0.5");
        p.set_choices(hud, &[]);
        assert_eq!(p.env_settings(), "GALLIUM_HUD_PERIOD=0.5");
    }

    #[test]
    fn known_variable_list() {
        let known = known_variables();
        assert!(known.len() > 40);
        let wine = known.iter().find(|v| v.name == "WINEPREFIX").unwrap();
        assert_eq!(wine.values, KnownValues::UserInput);
        assert_eq!(wine.group, "Wine");
        assert!(known.iter().all(|v| is_valid_env_name(&v.name)));
    }

    #[test]
    fn binary_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("game");
        std::fs::write(&bin, "").unwrap();
        let path = std::env::join_paths([Path::new("relative"), dir.path()]).unwrap();
        // Not executable yet.
        assert_eq!(resolve_binary("game", Some(&path)), None);
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(resolve_binary(" game ", Some(&path)), Some(bin));
        assert_eq!(
            resolve_binary("./x/y", Some(&path)),
            Some(PathBuf::from("./x/y"))
        );
        assert_eq!(resolve_binary("", Some(&path)), None);
    }

    #[test]
    fn log_paths() {
        let mut p = LaunchProfile {
            log_file: "gears.log".to_owned(),
            ..Default::default()
        };
        let data = Path::new("/home/u/.local/share/radeon-profile");
        assert_eq!(p.log_path("T", Some(data)), Some(data.join("gears.log")));
        assert_eq!(p.log_path("T", None), None);
        p.log_file = "/var/log/x".to_owned();
        p.log_file_append_date = true;
        assert_eq!(
            p.log_path("2026-12-15_10-00-00", None),
            Some(PathBuf::from("/var/log/x_2026-12-15_10-00-00"))
        );
        p.log_file = " ".to_owned();
        assert_eq!(p.log_path("T", Some(data)), None);

        assert_eq!(
            resolve_data_dir(None, Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/home/u/.local/share/radeon-profile"))
        );
        assert_eq!(
            resolve_data_dir(Some(PathBuf::from("/d")), Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/d/radeon-profile"))
        );
        assert_eq!(resolve_data_dir(None, None), None);
    }

    #[test]
    fn gpu_log() {
        let p = LaunchProfile {
            name: "n".to_owned(),
            binary: "/b".to_owned(),
            arguments: "-x".to_owned(),
            env: vec![EnvVar::new("A", "1")],
            ..Default::default()
        };
        assert_eq!(
            log_header(&p)[0],
            "Profile: n; App: /b; Params: -x; Env: A=1"
        );
        let r = Readings {
            gpu_clock_mhz: Some(2600),
            mem_clock_mhz: Some(1000),
            gpu_voltage_mv: Some(1100),
            temp_edge_c: Some(45.5),
            power_level: Some(PowerLevel::Auto),
            ..Default::default()
        };
        assert_eq!(
            log_line("2026-12-15_10-00-00", &r),
            "2026-12-15_10-00-00;auto;2600MHz;1000MHz;;;1100mV;;45.5°C"
        );
        assert_eq!(log_line("t", &Readings::default()), "t;;;;;;;;");
        assert_eq!(log_header(&p)[1].split(';').count(), 9);
    }
}
