//! `radeon-profile`: monitor and control AMD GPUs.
//!
//! Without a command, opens the window. The commands are a command-line front-end to the
//! same features.

mod app;
mod curve_edit;
mod daemon;
mod events;
mod events_tab;
mod fan_tab;
mod format;
mod info_tab;
mod launch_run;
mod launch_tab;
mod model;
mod power_tab;
mod tray;

use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use radeon_profile_core::fan::FanController;
use radeon_profile_core::history::History;
use radeon_profile_core::settings::{ConfigPaths, Settings};
use radeon_profile_core::{Card, FanMode, PowerLevel, Sysfs, detect_cards};
use radeon_profile_protocol::{Client, Error as ProtocolError, PING_INTERVAL, Request};

const USAGE: &str = "\
Usage: radeon-profile [--card cardN] [COMMAND]

Without a command, opens the window.

Commands:
  status                 Show the card, its settings and current values
  displays               Show the display connectors and the connected monitors
  record SECONDS         Read the card for SECONDS, then show min/avg/max of each value
  watch [SECONDS]        Print the current values every SECONDS
                         (default: the refresh interval of the settings, or 1)
  fan auto               Let the firmware control the fan
  fan fixed PERCENT      Hold a fixed fan speed until Ctrl-C
  fan profiles           List the fan profiles (* marks the selected one)
  fan curve [PROFILE]    Follow a fan profile until Ctrl-C (default: the selected one)
  power-level LEVEL      Set power_dpm_force_performance_level
  power-profile INDEX    Select an entry of pp_power_profile_mode
  power-cap WATTS        Set the power cap

Fan profiles, the selected profile, the fan hysteresis and the refresh interval are read
from the settings of the C++ version (~/.config/radeon-profile/).

Reading works as a normal user. Changing settings goes through radeon-profile-daemon.
When this program exits, the daemon gives fan control back to the firmware.
Set RUST_LOG=debug for more details.";

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|a| a == "-h" || a == "--help" || a == "help")
    {
        println!("{USAGE}");
        return Ok(());
    }

    let card_name = match args.iter().position(|a| a == "--card") {
        Some(i) => {
            args.remove(i);
            if i >= args.len() {
                bail!("--card needs a card name, such as card1");
            }
            Some(args.remove(i))
        }
        None => None,
    };

    let sysfs = Sysfs::system();
    let card = match card_name {
        Some(name) => Card::open(&sysfs, &name)?,
        None => detect_cards(&sysfs)
            .into_iter()
            .next()
            .context("no AMD GPU using the amdgpu driver was found")?,
    };

    let settings = load_settings();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => app::run(
            card,
            fan_tab::Config {
                settings,
                read_from: ConfigPaths::for_user(),
                write_to: ConfigPaths::for_user_writing(),
            },
        )?,
        ["status"] => print!("{}", format::status(&card)),
        ["displays"] => print!("{}", format::displays(&card, &card.connectors(&sysfs))),
        ["record", seconds] => record(
            &card,
            seconds.parse().context("invalid number of seconds")?,
            settings.update_interval_s,
        )?,
        ["watch"] => watch(&card, settings.update_interval_s)?,
        ["watch", seconds] => watch(&card, seconds.parse().context("invalid number of seconds")?)?,
        ["fan", "auto"] => send(&Request::SetFanMode {
            card: name(&card),
            mode: FanMode::Auto,
        })?,
        ["fan", "fixed", percent] => fan_fixed(&card, percent.parse().context("invalid percent")?)?,
        ["fan", "profiles"] => print!("{}", format::fan_profiles(&settings)),
        ["fan", "curve"] => fan_curve(&card, &settings, None)?,
        ["fan", "curve", profile] => fan_curve(&card, &settings, Some(profile))?,
        ["power-level", level] => {
            let level: PowerLevel = level.parse()?;
            send(&Request::SetPowerLevel {
                card: name(&card),
                level,
            })?;
        }
        ["power-profile", index] => send(&Request::SetPowerProfile {
            card: name(&card),
            index: index.parse().context("invalid profile index")?,
        })?,
        ["power-cap", watts] => {
            let watts: f64 = watts.parse().context("invalid number of watts")?;
            if !(watts > 0.0 && watts < 10_000.0) {
                bail!("the power cap must be between 0 and 10000 W");
            }
            send(&Request::SetPowerCap {
                card: name(&card),
                microwatts: (watts * 1_000_000.0).round() as u64,
            })?;
        }
        _ => bail!("unknown command\n\n{USAGE}"),
    }
    Ok(())
}

fn load_settings() -> Settings {
    match ConfigPaths::for_user() {
        Some(paths) => {
            log::debug!("reading settings from {}", paths.settings.display());
            Settings::load(&paths)
        }
        None => {
            log::warn!("HOME is not set, using the default settings");
            Settings::default()
        }
    }
}

fn name(card: &Card) -> String {
    card.name().to_owned()
}

fn connect() -> Result<Client> {
    Client::connect().context("cannot talk to radeon-profile-daemon (is it running?)")
}

fn send(request: &Request) -> Result<()> {
    connect()?.request(request)?;
    Ok(())
}

fn watch(card: &Card, seconds: f64) -> Result<()> {
    if !(0.1..=3600.0).contains(&seconds) {
        bail!("the interval must be between 0.1 and 3600 seconds");
    }
    loop {
        println!("{}", format::readings_line(&card.read()));
        sleep(Duration::from_secs_f64(seconds));
    }
}

fn record(card: &Card, seconds: f64, interval: f64) -> Result<()> {
    if !(1.0..=86_400.0).contains(&seconds) {
        bail!("the duration must be between 1 and 86400 seconds");
    }
    let duration = Duration::from_secs_f64(seconds);
    let mut history = History::new(duration);
    let start = Instant::now();
    eprintln!(
        "Reading {} every {interval} s for {seconds} s...",
        card.name()
    );
    loop {
        history.push(card.read());
        if start.elapsed() >= duration {
            break;
        }
        sleep(Duration::from_secs_f64(interval));
    }
    print!("{}", format::stats(&history));
    Ok(())
}

fn pwm_for(card: &Card, percent: f32) -> Result<u32> {
    card.pwm_for_percent(percent)
        .with_context(|| format!("{}: fan control is not available", card.name()))
}

/// Switches the fan to manual mode, then calls `step` every second until the process ends.
/// `step` returns a new fan speed in percent, or `None` to keep the current one.
fn hold_fan(card: &Card, mut step: impl FnMut(&Card) -> Option<f32>) -> Result<()> {
    if !card.has_fan_control() {
        bail!("{}: fan control is not available", card.name());
    }
    let mut client = connect()?;
    client.request(&Request::SetFanMode {
        card: name(card),
        mode: FanMode::Manual,
    })?;
    eprintln!("Fan in manual mode. Press Ctrl-C to give control back to the firmware.");

    let lost = |err: ProtocolError| match err {
        ProtocolError::Disconnected => anyhow::anyhow!(
            "the daemon closed the connection (it does after {} s without a message) \
             and gave fan control back to the firmware",
            radeon_profile_protocol::WATCHDOG_TIMEOUT.as_secs()
        ),
        other => other.into(),
    };

    let mut last_request = Instant::now();
    loop {
        if let Some(percent) = step(card) {
            let pwm = pwm_for(card, percent)?;
            client
                .request(&Request::SetFanPwm {
                    card: name(card),
                    pwm,
                })
                .map_err(lost)?;
            last_request = Instant::now();
        } else if last_request.elapsed() >= PING_INTERVAL {
            client.ping().map_err(lost)?;
            last_request = Instant::now();
        }
        println!("{}", format::readings_line(&card.read()));
        sleep(Duration::from_secs(1));
    }
}

fn fan_fixed(card: &Card, percent: f32) -> Result<()> {
    if !(0.0..=100.0).contains(&percent) {
        bail!("the fan speed must be between 0 and 100 %");
    }
    let mut first = true;
    hold_fan(card, |_| std::mem::take(&mut first).then_some(percent))
}

fn fan_curve(card: &Card, settings: &Settings, profile: Option<&str>) -> Result<()> {
    let (name, curve) = match profile {
        Some(name) => settings
            .fan_profiles
            .get_key_value(name)
            .map(|(name, curve)| (name.as_str(), curve))
            .with_context(|| {
                format!("no fan profile named {name:?} (see `radeon-profile fan profiles`)")
            })?,
        None => settings.current_fan_profile(),
    };
    let hysteresis = settings.temperature_hysteresis_c;
    eprintln!(
        "Fan profile {name:?}: {}, hysteresis {hysteresis}°C",
        format::fan_curve(curve)
    );
    let mut controller = FanController::new(curve.clone(), hysteresis as f32);

    hold_fan(card, |card| {
        let readings = card.read();
        match readings.temp_edge_c.or(readings.temp_junction_c) {
            Some(temp) => controller.update(temp),
            None => {
                log::warn!("no temperature reading, running the fan at 100 %");
                Some(100.0)
            }
        }
    })
}
