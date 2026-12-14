use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::frame::{read_message, write_message};
use crate::message::{Request, Response};
use crate::{Error, PROTOCOL_VERSION, Result, SOCKET_PATH};

/// How long to wait for a response.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

/// A connection to the daemon.
#[derive(Debug)]
pub struct Client {
    stream: UnixStream,
}

impl Client {
    /// Connects to the daemon at [`SOCKET_PATH`] and checks the protocol version.
    pub fn connect() -> Result<Self> {
        Self::connect_to(Path::new(SOCKET_PATH))
    }

    pub fn connect_to(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(RESPONSE_TIMEOUT))?;
        let mut client = Self { stream };

        match client.exchange(&Request::Hello {
            version: PROTOCOL_VERSION,
        })? {
            Response::Hello { version } if version == PROTOCOL_VERSION => Ok(client),
            Response::Hello { version } => Err(Error::VersionMismatch {
                ours: PROTOCOL_VERSION,
                theirs: version,
            }),
            Response::Error(message) => Err(Error::Daemon(message)),
            other => Err(Error::UnexpectedResponse(other)),
        }
    }

    /// Sends a request and waits for the daemon to apply it.
    pub fn request(&mut self, request: &Request) -> Result<()> {
        match self.exchange(request)? {
            Response::Ok | Response::Pong => Ok(()),
            Response::Error(message) => Err(Error::Daemon(message)),
            other => Err(Error::UnexpectedResponse(other)),
        }
    }

    pub fn ping(&mut self) -> Result<()> {
        self.request(&Request::Ping)
    }

    fn exchange(&mut self, request: &Request) -> Result<Response> {
        write_message(&mut self.stream, request).map_err(closed_as_disconnected)?;
        read_message(&mut self.stream)
            .map_err(closed_as_disconnected)?
            .ok_or(Error::Disconnected)
    }
}

/// A connection the daemon closed fails with `BrokenPipe` or `ConnectionReset`, depending on
/// timing: report both as [`Error::Disconnected`].
fn closed_as_disconnected(err: Error) -> Error {
    match err {
        Error::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ) =>
        {
            Error::Disconnected
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_connection_is_disconnected() {
        let (client_side, server_side) = UnixStream::pair().unwrap();
        drop(server_side);
        let mut client = Client {
            stream: client_side,
        };
        assert!(matches!(client.ping(), Err(Error::Disconnected)));
    }
}
