//! A program started from a launch profile: its output, its state, and the GPU log written
//! while it runs.
//!
//! The program is started directly with [`Command`], as the user running the window: no shell
//! and no daemon. Standard output and error are read by two threads into one buffer (the C++
//! version merged them too). A supervisor thread waits for the program and, when the profile
//! has a log file, appends a line of GPU readings at every refresh interval.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;
use radeon_profile_core::launch::{self, LaunchProfile};

use crate::model::{self, SharedModel};

/// Output kept in memory for each program; older output is dropped.
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// How often the supervisor checks whether the program exited.
const POLL: Duration = Duration::from_millis(100);

/// The current local time, in the format of the C++ version (`2026-12-15_10-30-00`).
pub fn timestamp() -> String {
    jiff::ZonedDateTime::now()
        .strftime("%Y-%m-%d_%H-%M-%S")
        .to_string()
}

#[derive(Default)]
struct State {
    output: String,
    /// Bytes dropped from the start of `output`.
    dropped: usize,
    exit: Option<ExitStatus>,
    /// Why the GPU log could not be written, if it could not.
    log_error: Option<String>,
}

pub struct Run {
    pub name: String,
    /// The environment and the command, to show what runs.
    pub command_line: String,
    /// The GPU log, when the profile has one.
    pub log_path: Option<PathBuf>,
    pub started: String,
    child: Arc<Mutex<Child>>,
    state: Arc<Mutex<State>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts the program of `profile`. With `with_system_env`, it gets the environment of this
/// process plus the variables of the profile; otherwise only the variables of the profile.
pub fn start(
    profile: &LaunchProfile,
    with_system_env: bool,
    model: SharedModel,
    interval: Duration,
    ctx: egui::Context,
) -> Result<Run, String> {
    profile.validate()?;
    let binary = Path::new(&profile.binary);
    if !launch::is_executable(binary) {
        return Err(format!(
            "{} does not exist or is not executable",
            binary.display()
        ));
    }

    let mut command = Command::new(binary);
    command
        .args(profile.argument_list())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !with_system_env {
        command.env_clear();
    }
    for var in &profile.env {
        command.env(&var.name, &var.value);
    }

    let started = timestamp();
    let state = Arc::new(Mutex::new(State::default()));

    let mut child = command
        .spawn()
        .map_err(|err| format!("cannot start {}: {err}", binary.display()))?;
    log::info!("started {} (pid {})", binary.display(), child.id());

    let log_path = profile.log_path(&started, launch::data_dir().as_deref());
    let log = match &log_path {
        Some(path) => match open_log(path, profile) {
            Ok(file) => Some(file),
            Err(err) => {
                let err = format!("cannot write the GPU log {}: {err}", path.display());
                log::warn!("{err}");
                lock(&state).log_error = Some(err);
                None
            }
        },
        None => None,
    };

    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, state.clone(), ctx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(stderr, state.clone(), ctx.clone());
    }
    let child = Arc::new(Mutex::new(child));
    spawn_supervisor(
        child.clone(),
        state.clone(),
        log.map(|file| (file, model)),
        interval,
        ctx,
    );

    let env = profile.env_settings();
    let mut command_line = format!("{env} {}", profile.binary);
    if !profile.arguments.is_empty() {
        command_line.push(' ');
        command_line.push_str(&profile.arguments);
    }
    Ok(Run {
        name: profile.name.clone(),
        command_line: command_line.trim_start().to_owned(),
        log_path,
        started,
        child,
        state,
    })
}

fn open_log(path: &Path, profile: &LaunchProfile) -> std::io::Result<File> {
    // Only the data directory is created; another directory must exist.
    if let (Some(data), Some(parent)) = (launch::data_dir(), path.parent())
        && parent.starts_with(&data)
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = File::create(path)?;
    for line in launch::log_header(profile) {
        writeln!(file, "{line}")?;
    }
    Ok(file)
}

fn spawn_reader(stream: impl Read + Send + 'static, state: Arc<Mutex<State>>, ctx: egui::Context) {
    let spawned = std::thread::Builder::new()
        .name("launch output".to_owned())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        append(&mut lock(&state), &String::from_utf8_lossy(&line));
                        ctx.request_repaint();
                    }
                    Err(err) => {
                        log::warn!("cannot read the output of the program: {err}");
                        break;
                    }
                }
            }
        });
    if let Err(err) = spawned {
        log::error!("cannot start a thread to read the program output: {err}");
    }
}

fn append(state: &mut State, text: &str) {
    state.output.push_str(text);
    if state.output.len() > MAX_OUTPUT_BYTES {
        let mut cut = state.output.len() - MAX_OUTPUT_BYTES / 2;
        while !state.output.is_char_boundary(cut) {
            cut += 1;
        }
        state.output.drain(..cut);
        state.dropped += cut;
    }
}

fn spawn_supervisor(
    child: Arc<Mutex<Child>>,
    state: Arc<Mutex<State>>,
    mut log: Option<(File, SharedModel)>,
    interval: Duration,
    ctx: egui::Context,
) {
    let spawned = std::thread::Builder::new()
        .name("launch supervisor".to_owned())
        .spawn(move || {
            let mut next_log = Instant::now();
            loop {
                let exit = lock(&child).try_wait();
                match exit {
                    Ok(Some(status)) => {
                        log::info!("program exited: {status}");
                        lock(&state).exit = Some(status);
                        break;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        log::warn!("cannot wait for the program: {err}");
                        break;
                    }
                }
                if let Some((file, model)) = &mut log
                    && Instant::now() >= next_log
                {
                    next_log += interval;
                    let readings = model::lock(model).history.latest().cloned();
                    let line = launch::log_line(&timestamp(), &readings.unwrap_or_default());
                    if let Err(err) = writeln!(file, "{line}") {
                        log::warn!("cannot write the GPU log: {err}");
                        lock(&state).log_error = Some(format!("cannot write the GPU log: {err}"));
                        log = None;
                    }
                }
                std::thread::sleep(POLL);
            }
            ctx.request_repaint();
        });
    if let Err(err) = spawned {
        log::error!("cannot start a thread to wait for the program: {err}");
    }
}

impl Run {
    pub fn is_running(&self) -> bool {
        lock(&self.state).exit.is_none()
    }

    /// `running`, or how the program ended.
    pub fn status(&self) -> String {
        match lock(&self.state).exit {
            None => "running".to_owned(),
            Some(status) => describe_exit(status),
        }
    }

    pub fn log_error(&self) -> Option<String> {
        lock(&self.state).log_error.clone()
    }

    /// Calls `f` with the output so far.
    pub fn with_output<T>(&self, f: impl FnOnce(&str, usize) -> T) -> T {
        let state = lock(&self.state);
        f(&state.output, state.dropped)
    }

    /// Kills the program (`SIGKILL`).
    pub fn stop(&self) {
        if self.is_running()
            && let Err(err) = lock(&self.child).kill()
        {
            log::warn!("cannot stop {}: {err}", self.name);
        }
    }

    /// Saves the output to a new file of the data directory and returns its path.
    pub fn save_output(&self) -> Result<PathBuf, String> {
        let dir =
            launch::data_dir().ok_or_else(|| "no data directory (HOME is not set)".to_owned())?;
        std::fs::create_dir_all(&dir)
            .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        let path = dir.join(format!(
            "output_{}_{}.txt",
            file_name_part(&self.name),
            timestamp()
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|err| format!("cannot create {}: {err}", path.display()))?;
        self.with_output(|output, _| file.write_all(output.as_bytes()))
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(path)
    }
}

fn describe_exit(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt as _;
    match (status.code(), status.signal()) {
        (Some(0), _) => "exited normally".to_owned(),
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("killed by signal {signal}"),
        (None, None) => format!("ended: {status}"),
    }
}

/// `name` made safe for a file name: letters, digits, `-`, `_` and `.` are kept.
fn file_name_part(name: &str) -> String {
    let part: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let part = part.trim_start_matches('.');
    if part.is_empty() {
        "profile".to_owned()
    } else {
        part.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use radeon_profile_core::launch::EnvVar;
    use radeon_profile_core::testing::FakeCard;
    use radeon_profile_core::{Card, Readings};

    use crate::model::Model;

    fn model() -> (FakeCard, SharedModel) {
        let fake = FakeCard::new("card1");
        let card = Card::open(&fake.sysfs(), "card1").unwrap();
        let model = Model::new(card);
        model::lock(&model).history.push(Readings {
            gpu_clock_mhz: Some(500),
            ..Default::default()
        });
        (fake, model)
    }

    fn wait(run: &Run) {
        let start = Instant::now();
        while run.is_running() {
            assert!(start.elapsed() < Duration::from_secs(10), "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The readers may still be appending the last lines.
        std::thread::sleep(Duration::from_millis(100));
    }

    #[test]
    fn runs_without_a_shell_and_logs() {
        let (_fake, model) = model();
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("gpu.log");
        let profile = LaunchProfile {
            name: "env".to_owned(),
            binary: "/usr/bin/env".to_owned(),
            arguments: "\"$HOME; *\"".to_owned(),
            env: vec![EnvVar::new("A", "x y")],
            log_file: log.to_string_lossy().into_owned(),
            log_file_append_date: false,
        };
        let run = start(
            &profile,
            false,
            model,
            Duration::from_millis(10),
            egui::Context::default(),
        )
        .unwrap();
        wait(&run);
        // `env` got only A, and the argument as one word, not expanded: it tries to run it.
        run.with_output(|output, _| {
            assert!(output.contains("$HOME; *"), "{output}");
        });
        assert_eq!(run.status(), "exited with code 127");
        assert_eq!(run.command_line, "A=\"x y\" /usr/bin/env \"$HOME; *\"");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.starts_with("Profile: env; App: /usr/bin/env;"),
            "{text}"
        );

        let profile = LaunchProfile {
            arguments: String::new(),
            log_file: String::new(),
            ..profile
        };
        let (_fake, model) = self::model();
        let run = start(
            &profile,
            false,
            model,
            Duration::from_secs(1),
            egui::Context::default(),
        )
        .unwrap();
        wait(&run);
        run.with_output(|output, _| assert_eq!(output, "A=x y\n"));
        assert_eq!(run.status(), "exited normally");
    }

    #[test]
    fn stop_and_errors() {
        let (_fake, model) = model();
        let mut profile = LaunchProfile {
            name: "sleep".to_owned(),
            binary: "/bin/sleep".to_owned(),
            arguments: "30".to_owned(),
            ..Default::default()
        };
        let run = start(
            &profile,
            true,
            model.clone(),
            Duration::from_secs(1),
            egui::Context::default(),
        )
        .unwrap();
        assert!(run.is_running());
        run.stop();
        wait(&run);
        assert_eq!(run.status(), "killed by signal 9");

        profile.binary = "/nonexistent/program".to_owned();
        let err = start(
            &profile,
            true,
            model,
            Duration::from_secs(1),
            egui::Context::default(),
        );
        assert!(err.is_err());
    }

    #[test]
    fn output_is_bounded() {
        let mut state = State::default();
        let chunk = "é".repeat(1000);
        for _ in 0..3000 {
            append(&mut state, &chunk);
        }
        assert!(state.output.len() <= MAX_OUTPUT_BYTES);
        assert_eq!(state.output.len() + state.dropped, 3000 * chunk.len());
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name_part("glxgears & hud"), "glxgears___hud");
        assert_eq!(file_name_part("../x/y"), "_x_y");
        assert_eq!(file_name_part("..."), "profile");
        assert_eq!(file_name_part("jeu-1.2"), "jeu-1.2");
    }

    #[test]
    fn exit_descriptions() {
        use std::os::unix::process::ExitStatusExt as _;
        assert_eq!(describe_exit(ExitStatus::from_raw(0)), "exited normally");
        assert_eq!(
            describe_exit(ExitStatus::from_raw(3 << 8)),
            "exited with code 3"
        );
        assert_eq!(describe_exit(ExitStatus::from_raw(9)), "killed by signal 9");
    }
}
