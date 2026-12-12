use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Root of the filesystem that holds `sys/class/drm` and `usr/share/hwdata/pci.ids`.
///
/// [`Sysfs::system`] uses `/`; tests point it at a fake directory tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sysfs {
    root: PathBuf,
}

impl Sysfs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The real system: `/`.
    pub fn system() -> Self {
        Self::new("/")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `relative` is joined to the root, so it must not start with `/`.
    pub(crate) fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }
}

impl Default for Sysfs {
    fn default() -> Self {
        Self::system()
    }
}

/// Reads a sysfs file, trimmed. Missing, unreadable or empty files give `None`.
pub(crate) fn read_string(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Err(err) => {
            if err.kind() != io::ErrorKind::NotFound {
                log::debug!("cannot read {}: {err}", path.display());
            }
            None
        }
    }
}

/// Reads and parses a sysfs file holding a single value.
pub(crate) fn read_parsed<T: FromStr>(path: &Path) -> Option<T> {
    read_string(path)?.parse().ok()
}
