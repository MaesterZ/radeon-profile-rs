//! `radeon-profile-daemon`: applies fan and power settings for `radeon-profile`.
//!
//! Runs as root and listens on a Unix socket open to every local user, so every request is
//! treated as hostile: clients name a card and a setting, never a path, and values are
//! validated by `radeon-profile-core` before anything is written.

mod session;

use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use radeon_profile_core::Sysfs;
use radeon_profile_protocol::{PROTOCOL_VERSION, SOCKET_PATH};

/// Connections served at the same time; more are refused.
const MAX_CLIENTS: usize = 8;

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    log::info!(
        "radeon-profile-daemon {} (protocol version {PROTOCOL_VERSION})",
        env!("CARGO_PKG_VERSION")
    );

    let listener = bind(Path::new(SOCKET_PATH))?;
    log::info!("listening on {SOCKET_PATH}");

    let sysfs = Arc::new(Sysfs::system());
    let clients = Arc::new(AtomicUsize::new(0));

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(err) => {
                log::warn!("accept failed: {err}");
                continue;
            }
        };

        if clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::SeqCst);
            log::warn!("refusing a client: {MAX_CLIENTS} clients already connected");
            continue;
        }

        let sysfs = Arc::clone(&sysfs);
        let thread_clients = Arc::clone(&clients);
        let spawned = std::thread::Builder::new()
            .name("client".to_owned())
            .spawn(move || {
                session::run(stream, &sysfs);
                thread_clients.fetch_sub(1, Ordering::SeqCst);
            });
        if let Err(err) = spawned {
            clients.fetch_sub(1, Ordering::SeqCst);
            log::error!("cannot start a client thread: {err}");
        }
    }
    Ok(())
}

/// Creates the socket, replacing a stale one, and lets every local user connect to it.
fn bind(path: &Path) -> Result<UnixListener> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))
            .with_context(|| format!("cannot set the permissions of {}", dir.display()))?;
    }

    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path)
            .with_context(|| format!("cannot remove the stale socket {}", path.display()))?,
        Ok(_) => anyhow::bail!("{} exists and is not a socket", path.display()),
        Err(_) => {}
    }

    let listener =
        UnixListener::bind(path).with_context(|| format!("cannot listen on {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o666))
        .with_context(|| format!("cannot set the permissions of {}", path.display()))?;
    Ok(listener)
}
