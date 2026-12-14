//! The connection of the window to `radeon-profile-daemon`.
//!
//! Connects when the first setting is changed, keeps the connection alive with pings, and
//! reconnects at the next change after an error. While connected, the daemon gives the fan back
//! to the firmware if the window stops answering.

use std::time::Instant;

use radeon_profile_protocol::{Client, PING_INTERVAL, Request};

#[derive(Default)]
pub struct Daemon {
    client: Option<Client>,
    last_message: Option<Instant>,
    error: Option<String>,
}

impl Daemon {
    /// Sends a request; on error, the message is kept for [`Daemon::status`].
    pub fn request(&mut self, request: &Request) -> Result<(), String> {
        let result = self.try_request(request);
        if let Err(err) = &result {
            log::warn!("daemon: {err}");
            self.client = None;
            self.error = Some(err.clone());
        } else {
            self.error = None;
        }
        result
    }

    fn try_request(&mut self, request: &Request) -> Result<(), String> {
        let client = match &mut self.client {
            Some(client) => client,
            None => self.client.insert(Client::connect().map_err(|err| {
                format!("cannot talk to radeon-profile-daemon (is it running?): {err}")
            })?),
        };
        client.request(request).map_err(|err| err.to_string())?;
        self.last_message = Some(Instant::now());
        Ok(())
    }

    /// Pings the daemon when nothing was sent for [`PING_INTERVAL`].
    pub fn keep_alive(&mut self) -> Result<(), String> {
        if self.client.is_none()
            || self
                .last_message
                .is_some_and(|last| last.elapsed() < PING_INTERVAL)
        {
            return Ok(());
        }
        self.request(&Request::Ping)
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    /// The last error, if the last request failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}
