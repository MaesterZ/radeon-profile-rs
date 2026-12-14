//! One client connection.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use radeon_profile_core::{Card, FanMode, Sysfs};
use radeon_profile_protocol::{
    Error, PROTOCOL_VERSION, Request, Response, WATCHDOG_TIMEOUT, read_message, write_message,
};

/// Serves a client until it disconnects, misbehaves or stops sending (watchdog), then puts
/// the fans it switched to manual back to automatic control.
pub fn run(stream: UnixStream, sysfs: &Sysfs) {
    log::info!("client connected");
    if let Err(err) = stream.set_read_timeout(Some(WATCHDOG_TIMEOUT)) {
        log::error!("cannot set the watchdog timeout: {err}");
        return;
    }

    let mut session = Session::new(sysfs);
    match session.serve(&mut &stream) {
        Ok(()) => log::info!("client disconnected"),
        Err(Error::Io(err))
            if matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            log::warn!("client silent for {WATCHDOG_TIMEOUT:?}, closing the connection");
        }
        Err(err) => log::warn!("closing the connection: {err}"),
    }
    session.restore_fans();
}

struct Session<'a> {
    sysfs: &'a Sysfs,
    /// Cards whose fan this client switched to manual.
    manual_fans: BTreeSet<String>,
}

impl<'a> Session<'a> {
    fn new(sysfs: &'a Sysfs) -> Self {
        Self {
            sysfs,
            manual_fans: BTreeSet::new(),
        }
    }

    fn serve(&mut self, stream: &mut (impl Read + Write)) -> Result<(), Error> {
        match read_message(stream)? {
            None => return Ok(()),
            Some(Request::Hello { version }) if version == PROTOCOL_VERSION => {
                write_message(
                    stream,
                    &Response::Hello {
                        version: PROTOCOL_VERSION,
                    },
                )?;
            }
            Some(Request::Hello { version }) => {
                let err = Error::VersionMismatch {
                    ours: PROTOCOL_VERSION,
                    theirs: version,
                };
                write_message(stream, &Response::Error(err.to_string()))?;
                return Err(err);
            }
            Some(other) => {
                let message = format!("expected hello, got {other:?}");
                write_message(stream, &Response::Error(message.clone()))?;
                return Err(Error::Daemon(message));
            }
        }

        loop {
            let response = match read_message(stream) {
                Ok(None) => return Ok(()),
                Ok(Some(request)) => self.handle(request),
                // The frame was read whole, so the stream is still in sync.
                Err(err @ (Error::Malformed { .. } | Error::InvalidUtf8)) => {
                    log::warn!("{err}");
                    Response::Error(err.to_string())
                }
                Err(err) => return Err(err),
            };
            write_message(stream, &response)?;
        }
    }

    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            Request::Hello { .. } => Response::Error("already connected".to_owned()),
            request => match self.apply(&request) {
                Ok(()) => Response::Ok,
                Err(err) => {
                    log::warn!("{request:?} failed: {err}");
                    Response::Error(err.to_string())
                }
            },
        }
    }

    fn apply(&mut self, request: &Request) -> radeon_profile_core::Result<()> {
        match request {
            Request::Hello { .. } | Request::Ping => Ok(()),
            Request::SetFanMode { card, mode } => {
                // Remember before writing: if the write half succeeds, still restore later.
                if *mode == FanMode::Manual {
                    self.manual_fans.insert(card.clone());
                }
                self.card(card)?.set_fan_mode(*mode)?;
                if *mode == FanMode::Auto {
                    self.manual_fans.remove(card);
                }
                Ok(())
            }
            Request::SetFanPwm { card, pwm } => self.card(card)?.set_fan_pwm(*pwm),
            Request::SetPowerLevel { card, level } => self.card(card)?.set_power_level(*level),
            Request::SetPowerProfile { card, index } => self.card(card)?.set_power_profile(*index),
            Request::SetPowerCap { card, microwatts } => {
                self.card(card)?.set_power_cap(*microwatts)
            }
        }
    }

    /// Opened for each request, so a card that went away is noticed.
    fn card(&self, name: &str) -> radeon_profile_core::Result<Card> {
        Card::open(self.sysfs, name)
    }

    fn restore_fans(&mut self) {
        for name in std::mem::take(&mut self.manual_fans) {
            log::warn!("{name}: restoring automatic fan control");
            if let Err(err) = self
                .card(&name)
                .and_then(|card| card.set_fan_mode(FanMode::Auto))
            {
                log::error!("{name}: cannot restore automatic fan control: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radeon_profile_core::testing::FakeCard;
    use radeon_profile_protocol::{read_frame, write_frame};
    use std::io::Cursor;

    /// Feeds requests to a session and returns its responses.
    struct Exchange {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Exchange {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Exchange {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn frames(requests: &[&str]) -> Exchange {
        let mut input = Vec::new();
        for request in requests {
            write_frame(&mut input, request.as_bytes()).unwrap();
        }
        Exchange {
            input: Cursor::new(input),
            output: Vec::new(),
        }
    }

    fn responses(exchange: &Exchange) -> Vec<String> {
        let mut reader = exchange.output.as_slice();
        let mut out = Vec::new();
        while let Some(frame) = read_frame(&mut reader).unwrap() {
            out.push(String::from_utf8(frame).unwrap());
        }
        out
    }

    #[test]
    fn applies_requests() {
        let fake = FakeCard::new("card1");
        let sysfs = fake.sysfs();
        let mut session = Session::new(&sysfs);
        let mut exchange = frames(&[
            "hello 1",
            "ping",
            "fan-mode card1 manual",
            "pwm card1 200",
            "power-level card1 manual",
            "power-profile card1 5",
            "power-cap card1 70000000",
        ]);

        session.serve(&mut exchange).unwrap();
        assert_eq!(
            responses(&exchange),
            ["hello 1", "pong", "ok", "ok", "ok", "ok", "ok"]
        );
        assert_eq!(fake.hwmon("pwm1_enable"), "1\n");
        assert_eq!(fake.hwmon("pwm1"), "200\n");
        assert_eq!(fake.device("power_dpm_force_performance_level"), "manual\n");
        assert_eq!(fake.device("pp_power_profile_mode"), "5\n");
        assert_eq!(fake.hwmon("power1_cap"), "70000000\n");

        // The client went away: the fan goes back to automatic control.
        session.restore_fans();
        assert_eq!(fake.hwmon("pwm1_enable"), "2\n");
    }

    #[test]
    fn errors_are_reported_and_the_session_continues() {
        let fake = FakeCard::new("card1");
        let sysfs = fake.sysfs();
        let mut session = Session::new(&sysfs);
        let mut exchange = frames(&[
            "hello 1",
            "pwm card1 9999",
            "pwm card9 10",
            "pwm ../../../etc/shadow 10",
            "power-profile card1 6",
            "hello 1",
            "ping",
        ]);

        session.serve(&mut exchange).unwrap();
        let out = responses(&exchange);
        assert_eq!(out.len(), 7);
        assert_eq!(out[0], "hello 1");
        assert!(out[1..6].iter().all(|r| r.starts_with("error ")), "{out:?}");
        assert_eq!(out[6], "pong");
        assert_eq!(fake.hwmon("pwm1"), "89\n");
    }

    #[test]
    fn version_mismatch() {
        let fake = FakeCard::new("card1");
        let sysfs = fake.sysfs();
        let mut exchange = frames(&["hello 99", "pwm card1 0"]);

        let result = Session::new(&sysfs).serve(&mut exchange);
        assert!(matches!(
            result,
            Err(Error::VersionMismatch {
                ours: 1,
                theirs: 99
            })
        ));
        let out = responses(&exchange);
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("version mismatch"), "{out:?}");
        assert_eq!(fake.hwmon("pwm1"), "89\n");
    }

    #[test]
    fn hello_is_required_first() {
        let fake = FakeCard::new("card1");
        let sysfs = fake.sysfs();
        let mut exchange = frames(&["fan-mode card1 manual"]);

        assert!(Session::new(&sysfs).serve(&mut exchange).is_err());
        assert_eq!(fake.hwmon("pwm1_enable"), "2\n");
    }

    #[test]
    fn auto_mode_forgets_the_fan() {
        let fake = FakeCard::new("card1");
        let sysfs = fake.sysfs();
        let mut session = Session::new(&sysfs);
        let mut exchange = frames(&["hello 1", "fan-mode card1 manual", "fan-mode card1 auto"]);

        session.serve(&mut exchange).unwrap();
        assert!(session.manual_fans.is_empty());
    }
}
