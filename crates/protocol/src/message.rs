use std::fmt::Display;
use std::str::FromStr;

use radeon_profile_core::{FanMode, PowerLevel, is_valid_card_name};

use crate::{Error, Result};

/// A message that can be encoded to and decoded from a frame's text.
pub trait Message: Sized {
    fn encode(&self) -> String;
    fn decode(text: &str) -> Result<Self>;
}

/// Client to daemon. Cards are named `card<N>`; the client never sends file paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// First message of a connection.
    Hello {
        version: u32,
    },
    /// Keeps the connection alive (see [`crate::WATCHDOG_TIMEOUT`]).
    Ping,
    SetFanMode {
        card: String,
        mode: FanMode,
    },
    /// Raw `pwm1` value, from 0 to `pwm1_max`.
    SetFanPwm {
        card: String,
        pwm: u32,
    },
    SetPowerLevel {
        card: String,
        level: PowerLevel,
    },
    /// Index of an entry of `pp_power_profile_mode`.
    SetPowerProfile {
        card: String,
        index: u32,
    },
    SetPowerCap {
        card: String,
        microwatts: u64,
    },
}

/// Daemon to client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Hello { version: u32 },
    Pong,
    Ok,
    Error(String),
}

fn fan_mode_str(mode: FanMode) -> &'static str {
    match mode {
        FanMode::Manual => "manual",
        FanMode::Auto => "auto",
    }
}

impl Message for Request {
    fn encode(&self) -> String {
        match self {
            Self::Hello { version } => format!("hello {version}"),
            Self::Ping => "ping".to_owned(),
            Self::SetFanMode { card, mode } => format!("fan-mode {card} {}", fan_mode_str(*mode)),
            Self::SetFanPwm { card, pwm } => format!("pwm {card} {pwm}"),
            Self::SetPowerLevel { card, level } => format!("power-level {card} {level}"),
            Self::SetPowerProfile { card, index } => format!("power-profile {card} {index}"),
            Self::SetPowerCap { card, microwatts } => format!("power-cap {card} {microwatts}"),
        }
    }

    fn decode(text: &str) -> Result<Self> {
        let mut args = Args::new(text);
        let request = match args.word()? {
            "hello" => Self::Hello {
                version: args.parse()?,
            },
            "ping" => Self::Ping,
            "fan-mode" => Self::SetFanMode {
                card: args.card()?,
                mode: match args.word()? {
                    "manual" => FanMode::Manual,
                    "auto" => FanMode::Auto,
                    other => return Err(args.malformed(format!("unknown fan mode {other:?}"))),
                },
            },
            "pwm" => Self::SetFanPwm {
                card: args.card()?,
                pwm: args.parse()?,
            },
            "power-level" => {
                let card = args.card()?;
                let word = args.word()?;
                let level = word
                    .parse()
                    .map_err(|err| args.malformed(format!("{err}")))?;
                Self::SetPowerLevel { card, level }
            }
            "power-profile" => Self::SetPowerProfile {
                card: args.card()?,
                index: args.parse()?,
            },
            "power-cap" => Self::SetPowerCap {
                card: args.card()?,
                microwatts: args.parse()?,
            },
            other => return Err(args.malformed(format!("unknown request {other:?}"))),
        };
        args.end()?;
        Ok(request)
    }
}

impl Message for Response {
    fn encode(&self) -> String {
        match self {
            Self::Hello { version } => format!("hello {version}"),
            Self::Pong => "pong".to_owned(),
            Self::Ok => "ok".to_owned(),
            // Keep the message on one line.
            Self::Error(message) => format!("error {}", message.replace(['\n', '\r'], " ")),
        }
    }

    fn decode(text: &str) -> Result<Self> {
        if let Some(message) = text.strip_prefix("error ") {
            return Ok(Self::Error(message.to_owned()));
        }
        let mut args = Args::new(text);
        let response = match args.word()? {
            "hello" => Self::Hello {
                version: args.parse()?,
            },
            "pong" => Self::Pong,
            "ok" => Self::Ok,
            other => return Err(args.malformed(format!("unknown response {other:?}"))),
        };
        args.end()?;
        Ok(response)
    }
}

/// Space-separated words of a message.
struct Args<'a> {
    text: &'a str,
    words: std::str::Split<'a, char>,
}

impl<'a> Args<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            words: text.split(' '),
        }
    }

    fn malformed(&self, reason: impl Into<String>) -> Error {
        Error::Malformed {
            message: self.text.chars().take(100).collect(),
            reason: reason.into(),
        }
    }

    fn word(&mut self) -> Result<&'a str> {
        match self.words.next() {
            Some(word) if !word.is_empty() => Ok(word),
            _ => Err(self.malformed("missing argument")),
        }
    }

    fn parse<T: FromStr>(&mut self) -> Result<T>
    where
        T::Err: Display,
    {
        let word = self.word()?;
        word.parse()
            .map_err(|err| self.malformed(format!("invalid number {word:?}: {err}")))
    }

    fn card(&mut self) -> Result<String> {
        let word = self.word()?;
        if !is_valid_card_name(word) {
            return Err(self.malformed(format!("invalid card name {word:?}")));
        }
        Ok(word.to_owned())
    }

    fn end(&mut self) -> Result<()> {
        match self.words.next() {
            None => Ok(()),
            Some(_) => Err(self.malformed("too many arguments")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> String {
        "card1".to_owned()
    }

    #[test]
    fn requests_round_trip() {
        let requests = [
            Request::Hello { version: 1 },
            Request::Ping,
            Request::SetFanMode {
                card: card(),
                mode: FanMode::Manual,
            },
            Request::SetFanMode {
                card: card(),
                mode: FanMode::Auto,
            },
            Request::SetFanPwm {
                card: card(),
                pwm: 128,
            },
            Request::SetPowerLevel {
                card: card(),
                level: PowerLevel::ProfilePeak,
            },
            Request::SetPowerProfile {
                card: card(),
                index: 3,
            },
            Request::SetPowerCap {
                card: card(),
                microwatts: 80_000_000,
            },
        ];
        for request in requests {
            assert_eq!(Request::decode(&request.encode()).unwrap(), request);
        }
        assert_eq!(
            Request::SetFanPwm {
                card: card(),
                pwm: 7
            }
            .encode(),
            "pwm card1 7"
        );
    }

    #[test]
    fn responses_round_trip() {
        let responses = [
            Response::Hello { version: 1 },
            Response::Pong,
            Response::Ok,
            Response::Error("card1: fan control is not available".to_owned()),
        ];
        for response in responses {
            assert_eq!(Response::decode(&response.encode()).unwrap(), response);
        }
        assert_eq!(Response::Error("a\nb".to_owned()).encode(), "error a b");
    }

    #[test]
    fn hostile_requests_are_rejected() {
        for text in [
            "",
            " ping",
            "ping extra",
            "pwm card1",
            "pwm card1 -1",
            "pwm card1 99999999999",
            "pwm ../../etc/passwd 1",
            "pwm card1/../.. 1",
            "pwm /sys/class/drm/card1/device/hwmon/hwmon3/pwm1 1",
            "fan-mode card1 off",
            "power-level card1 turbo",
            "power-level card1  auto",
            "power-cap card1 1e9",
            "2#255#/sys/class/drm/card1/device/hwmon/hwmon3/pwm1#",
        ] {
            assert!(
                matches!(Request::decode(text), Err(Error::Malformed { .. })),
                "accepted {text:?}"
            );
        }
    }
}
