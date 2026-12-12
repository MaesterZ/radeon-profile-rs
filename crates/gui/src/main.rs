//! `radeon-profile`: monitor and control AMD GPUs.
//!
//! The graphical interface comes later; for now this is a command-line front-end to test the
//! core and the daemon on real hardware.

mod format;

use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use radeon_profile_core::fan::{FanController, FanCurve};
use radeon_profile_core::{Card, FanMode, PowerLevel, Sysfs, detect_cards};
use radeon_profile_protocol::{Client, PING_INTERVAL, Request};

const USAGE: &str = "\
Usage: radeon-profile [--card cardN] [COMMAND]

Commands:
  status                 Show the card, its settings and current values (default)
  watch [SECONDS]        Print the current values every SECONDS (default 1)
  fan auto               Let the firmware control the fan
  fan fixed PERCENT      Hold a fixed fan speed until Ctrl-C
  fan curve [HYST]       Follow the default fan curve until Ctrl-C
                         (HYST: hysteresis in °C when cooling down, default 2)
  power-level LEVEL      Set power_dpm_force_performance_level
  power-profile INDEX    Select an entry of pp_power_profile_mode
  power-cap WATTS        Set the power cap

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

    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["status"] => print!("{}", format::status(&card)),
        ["watch"] => watch(&card, 1.0)?,
        ["watch", seconds] => watch(&card, seconds.parse().context("invalid number of seconds")?)?,
        ["fan", "auto"] => send(&Request::SetFanMode {
            card: name(&card),
            mode: FanMode::Auto,
        })?,
        ["fan", "fixed", percent] => fan_fixed(&card, percent.parse().context("invalid percent")?)?,
        ["fan", "curve"] => fan_curve(&card, 2.0)?,
        ["fan", "curve", hysteresis] => {
            fan_curve(&card, hysteresis.parse().context("invalid hysteresis")?)?
        }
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

    let mut last_request = Instant::now();
    loop {
        if let Some(percent) = step(card) {
            let pwm = pwm_for(card, percent)?;
            client.request(&Request::SetFanPwm {
                card: name(card),
                pwm,
            })?;
            last_request = Instant::now();
        } else if last_request.elapsed() >= PING_INTERVAL {
            client.ping()?;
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

fn fan_curve(card: &Card, hysteresis: f32) -> Result<()> {
    if !(0.0..=20.0).contains(&hysteresis) {
        bail!("the hysteresis must be between 0 and 20 °C");
    }
    let mut controller = FanController::new(FanCurve::default(), hysteresis);
    let points: Vec<String> = controller
        .curve()
        .points()
        .iter()
        .map(|p| format!("{}°C→{}%", p.temp_c, p.percent))
        .collect();
    eprintln!("Fan curve: {}", points.join(", "));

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
