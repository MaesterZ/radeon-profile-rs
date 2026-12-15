//! Running processes, read from `/proc`, to tell whether a binary is running.
//!
//! The C++ version ran `pidof`; the same matching rules are applied here to `/proc/<pid>/comm`,
//! `/proc/<pid>/cmdline` and `/proc/<pid>/exe`, without starting a process.

use std::path::{Path, PathBuf};

/// Root of the filesystem that holds `proc`. [`Procfs::system`] uses `/`; tests point it at a
/// fake directory tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Procfs {
    root: PathBuf,
}

impl Procfs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The real system: `/`.
    pub fn system() -> Self {
        Self::new("/")
    }

    /// The processes running now. Processes that exit while they are read, or whose files
    /// cannot be read, are left out.
    pub fn processes(&self) -> Processes {
        let dir = self.root.join("proc");
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) => {
                log::debug!("cannot list {}: {err}", dir.display());
                return Processes::default();
            }
        };
        let list = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let is_pid = entry.file_name().to_str().is_some_and(|name| {
                    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
                });
                is_pid.then(|| Process::read(&entry.path()))?
            })
            .collect();
        Processes { list }
    }
}

impl Default for Procfs {
    fn default() -> Self {
        Self::system()
    }
}

/// What identifies a process for [`Processes::is_running`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Process {
    /// `comm`: the name of the executable, cut to 15 bytes by the kernel.
    pub comm: String,
    /// The first argument of `cmdline`, empty for kernel threads.
    pub argv0: String,
    /// Target of the `exe` link, readable only for the user's own processes.
    pub exe: Option<String>,
}

impl Process {
    fn read(dir: &Path) -> Option<Self> {
        let comm = std::fs::read_to_string(dir.join("comm")).ok()?;
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or_default();
        let exe = std::fs::read_link(dir.join("exe"))
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned));
        Some(Self {
            comm: comm.trim_end_matches('\n').to_owned(),
            argv0: String::from_utf8_lossy(argv0).into_owned(),
            exe,
        })
    }

    /// Whether `binary` (a name or a path) names this process, with the rules of `pidof`: the
    /// name or path is compared to the first argument and to the executable, each also by its
    /// last component. Kernel threads, without arguments, are matched by `comm`.
    pub fn matches(&self, binary: &str) -> bool {
        if binary.is_empty() {
            return false;
        }
        let base = basename(binary);
        // Login shells start with `-`.
        let argv0 = self.argv0.strip_prefix('-').unwrap_or(&self.argv0);
        if argv0.is_empty() {
            return self.exe.is_none() && self.comm == binary;
        }
        if binary == argv0 || base == argv0 || binary == basename(argv0) {
            return true;
        }
        self.exe
            .as_deref()
            .is_some_and(|exe| binary == exe || binary == basename(exe))
    }
}

/// A snapshot of the running processes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Processes {
    pub list: Vec<Process>,
}

impl Processes {
    /// Whether a process of `binary` (a name or a path, as given to `pidof`) is running.
    pub fn is_running(&self, binary: &str) -> bool {
        let binary = binary.trim();
        self.list.iter().any(|p| p.matches(binary))
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(comm: &str, argv0: &str, exe: Option<&str>) -> Process {
        Process {
            comm: comm.to_owned(),
            argv0: argv0.to_owned(),
            exe: exe.map(str::to_owned),
        }
    }

    #[test]
    fn matching_like_pidof() {
        let game = process(
            "game.x86_64",
            "/opt/game/game.x86_64",
            Some("/opt/game/game.x86_64"),
        );
        assert!(game.matches("game.x86_64"));
        assert!(game.matches("/opt/game/game.x86_64"));
        assert!(!game.matches("/usr/bin/game.x86_64"));
        assert!(!game.matches("game"));
        assert!(!game.matches(""));

        // Relative argv[0]: a path whose last component is argv[0] matches.
        let shell = process("bash", "-bash", None);
        assert!(shell.matches("bash"));
        assert!(shell.matches("/bin/bash"));

        // Someone else's process: no exe link, argv[0] is enough.
        let other = process("Xorg", "/usr/lib/xorg/Xorg", None);
        assert!(other.matches("Xorg"));
        assert!(other.matches("/usr/lib/xorg/Xorg"));

        // Wine sets argv[0] to the Windows path, the exe link names the loader.
        let wine = process(
            "Game.exe",
            "C:\\Game\\Game.exe",
            Some("/usr/bin/wine64-preloader"),
        );
        assert!(wine.matches("wine64-preloader"));
        assert!(wine.matches("C:\\Game\\Game.exe"));

        let kthread = process("kworker/0:1", "", None);
        assert!(kthread.matches("kworker/0:1"));
        assert!(!kthread.matches("kworker"));
    }

    #[test]
    fn reads_a_fake_proc() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path().join("proc");
        let add = |pid: &str, comm: &str, cmdline: &[u8]| {
            let p = proc.join(pid);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(p.join("cmdline"), cmdline).unwrap();
        };
        add("1", "systemd", b"/sbin/init\0splash\0");
        add("42", "glxgears", b"glxgears\0-info\0");
        add("2", "kthreadd", b"");
        std::fs::create_dir_all(proc.join("self-not-a-pid")).unwrap();
        std::fs::write(proc.join("uptime"), "1 1\n").unwrap();

        let processes = Procfs::new(dir.path()).processes();
        assert_eq!(processes.list.len(), 3);
        assert!(processes.is_running("glxgears"));
        assert!(processes.is_running(" /usr/bin/glxgears "));
        assert!(processes.is_running("init"));
        assert!(processes.is_running("kthreadd"));
        assert!(!processes.is_running("splash"));

        // No /proc at all: nothing runs.
        let empty = tempfile::tempdir().unwrap();
        assert!(Procfs::new(empty.path()).processes().list.is_empty());
    }
}
