//! Messages between `radeon-profile` (the client) and `radeon-profile-daemon`.
//!
//! The client connects to the Unix socket [`SOCKET_PATH`], sends [`Request::Hello`] with its
//! [`PROTOCOL_VERSION`] and gets [`Response::Hello`] back, or an error when the versions differ.
//! Then each request gets exactly one response.
//!
//! Every message is a frame: a 4-byte big-endian length, then that many bytes of UTF-8 text
//! (`"pwm card1 128"`). Text keeps the daemon logs readable.
//!
//! The daemon resets the fans it switched to manual back to automatic when the client
//! disconnects or sends nothing for [`WATCHDOG_TIMEOUT`]. A client that keeps a manual fan
//! speed must send [`Request::Ping`] at least every [`PING_INTERVAL`].

mod client;
mod frame;
mod message;

use std::time::Duration;

pub use client::Client;
pub use frame::{MAX_FRAME_LEN, read_frame, read_message, write_frame, write_message};
pub use message::{Message, Request, Response};

/// Increase when a message changes, so that a mismatched client and daemon fail clearly.
pub const PROTOCOL_VERSION: u32 = 1;

/// Created by the daemon, writable by every local user.
pub const SOCKET_PATH: &str = "/run/radeon-profile/daemon.sock";

/// The daemon drops a client that sent nothing for this long, and restores automatic fan
/// control on the cards it had switched to manual.
pub const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(20);

/// How often a client keeping the connection open should send [`Request::Ping`].
pub const PING_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error("frame of {0} bytes is larger than the limit of {MAX_FRAME_LEN} bytes")]
    FrameTooLarge(usize),

    #[error("empty frame")]
    EmptyFrame,

    #[error("message is not valid UTF-8")]
    InvalidUtf8,

    #[error("malformed message {message:?}: {reason}")]
    Malformed { message: String, reason: String },

    #[error("the daemon closed the connection")]
    Disconnected,

    #[error(
        "protocol version mismatch: this program speaks version {ours}, the other side {theirs}"
    )]
    VersionMismatch { ours: u32, theirs: u32 },

    #[error("daemon: {0}")]
    Daemon(String),

    #[error("unexpected response from the daemon: {0:?}")]
    UnexpectedResponse(Response),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
