//! Running the events: checked at every update of the model, applied through the daemon.
//!
//! As `activateEvent` and `revokeEvent` of the C++ version, starting an event saves the state it
//! changes (power profile, power level, fan mode) and applies its changes; ending it restores
//! that state. Unlike the C++ version, only what the event changed is restored.

use radeon_profile_core::events::{Conditions, EventTracker, FanAction, Transition};
use radeon_profile_core::fan::FanController;
use radeon_profile_core::settings::Settings;
use radeon_profile_core::{Card, PowerLevel, Processes, Procfs, Readings};
use radeon_profile_protocol::Request;

use crate::daemon::Daemon;
use crate::model::{FanControl, FanModeChoice};

/// The state an event changed, to restore when it ends.
#[derive(Debug, Default)]
struct SavedState {
    power_profile: Option<u32>,
    power_level: Option<PowerLevel>,
    fan: Option<(FanModeChoice, u32)>,
}

pub struct EventControl {
    /// A copy of the settings of the window: events, whether they are tracked, fan profiles.
    settings: Settings,
    procfs: Procfs,
    tracker: EventTracker,
    saved: SavedState,
    /// The last errors while applying or reverting an event.
    pub message: Option<String>,
}

impl Default for EventControl {
    fn default() -> Self {
        Self::new(Procfs::system())
    }
}

/// The conditions at one update. Processes are only read if an event needs them.
struct Live<'a> {
    temp: Option<f32>,
    procfs: &'a Procfs,
    processes: Option<Processes>,
}

impl Conditions for Live<'_> {
    fn temperature_c(&self) -> Option<f32> {
        self.temp
    }

    fn is_running(&mut self, binary: &str) -> bool {
        self.processes
            .get_or_insert_with(|| self.procfs.processes())
            .is_running(binary)
    }
}

impl EventControl {
    pub fn new(procfs: Procfs) -> Self {
        Self {
            settings: Settings::default(),
            procfs,
            tracker: EventTracker::default(),
            saved: SavedState::default(),
            message: None,
        }
    }

    /// Follows the settings of the window, after they changed.
    pub fn sync(&mut self, settings: &Settings) {
        if self.settings != *settings {
            self.settings = settings.clone();
        }
    }

    /// The name of the active event.
    pub fn active(&self) -> Option<&str> {
        self.tracker.active()
    }

    /// Checks the events, at every update (`checkEvents` of the C++ version).
    pub fn tick(
        &mut self,
        card: &Card,
        readings: &Readings,
        fan: &mut FanControl,
        daemon: &mut Daemon,
    ) {
        if !self.settings.events_tracking {
            return;
        }
        let mut conditions = Live {
            temp: readings.temp_edge_c.or(readings.temp_junction_c),
            procfs: &self.procfs,
            processes: None,
        };
        match self.tracker.update(&self.settings.events, &mut conditions) {
            Some(Transition::Activate(name)) => self.activate(&name, card, readings, fan, daemon),
            Some(Transition::Revert(name)) => self.restore(&name, card, fan, daemon),
            None => {}
        }
    }

    /// Ends the active event by hand.
    pub fn revert(&mut self, card: &Card, fan: &mut FanControl, daemon: &mut Daemon) {
        if let Some(Transition::Revert(name)) = self.tracker.revert() {
            self.restore(&name, card, fan, daemon);
        }
    }

    fn activate(
        &mut self,
        name: &str,
        card: &Card,
        readings: &Readings,
        fan: &mut FanControl,
        daemon: &mut Daemon,
    ) {
        let Some(event) = self.settings.events.get(name).cloned() else {
            return;
        };
        log::info!("activating event {name:?}");
        self.saved = SavedState::default();
        let mut errors = Vec::new();
        let card_name = card.name().to_owned();

        if let Some(index) = event.power_profile {
            self.saved.power_profile = card
                .power_profiles()
                .into_iter()
                .find(|p| p.active && !p.is_custom())
                .map(|p| p.index);
            let request = Request::SetPowerProfile {
                card: card_name.clone(),
                index,
            };
            errors.extend(daemon.request(&request).err());
        }
        if let Some(level) = event.power_level {
            self.saved.power_level = readings.power_level;
            let request = Request::SetPowerLevel {
                card: card_name,
                level,
            };
            errors.extend(daemon.request(&request).err());
        }
        if event.fan != FanAction::NoChange && card.has_fan_control() {
            self.saved.fan = Some((fan.mode(), fan.fixed_percent()));
            fan.message = None;
            // `set_mode` only asks for a curve in curve mode.
            let curve = || selected_curve(&self.settings);
            match event.fan {
                FanAction::NoChange => {}
                FanAction::Auto => fan.set_mode(FanModeChoice::Auto, card, daemon, curve),
                FanAction::Fixed => {
                    fan.set_mode(FanModeChoice::Fixed, card, daemon, curve);
                    fan.set_fixed_percent(event.fan_percent);
                }
                FanAction::Profile => match self.settings.fan_profiles.get(&event.fan_profile) {
                    Some(curve) => {
                        let controller = FanController::new(
                            curve.clone(),
                            self.settings.temperature_hysteresis_c as f32,
                        );
                        follow_curve(fan, card, daemon, controller);
                    }
                    None => errors.push(format!(
                        "the fan profile {:?} does not exist",
                        event.fan_profile
                    )),
                },
            }
            errors.extend(fan.message.clone());
        }
        self.report(name, "start", errors);
    }

    fn restore(&mut self, name: &str, card: &Card, fan: &mut FanControl, daemon: &mut Daemon) {
        log::info!("reverting event {name:?}");
        let saved = std::mem::take(&mut self.saved);
        let mut errors = Vec::new();
        let card_name = card.name().to_owned();

        if let Some(index) = saved.power_profile {
            let request = Request::SetPowerProfile {
                card: card_name.clone(),
                index,
            };
            errors.extend(daemon.request(&request).err());
        }
        if let Some(level) = saved.power_level {
            let request = Request::SetPowerLevel {
                card: card_name,
                level,
            };
            errors.extend(daemon.request(&request).err());
        }
        if let Some((mode, percent)) = saved.fan {
            fan.message = None;
            match mode {
                FanModeChoice::Curve => {
                    follow_curve(fan, card, daemon, selected_curve(&self.settings));
                }
                _ => {
                    fan.set_mode(mode, card, daemon, || selected_curve(&self.settings));
                    if mode == FanModeChoice::Fixed {
                        fan.set_fixed_percent(percent);
                    }
                }
            }
            errors.extend(fan.message.clone());
        }
        self.report(name, "revert", errors);
    }

    fn report(&mut self, name: &str, what: &str, errors: Vec<String>) {
        self.message = (!errors.is_empty())
            .then(|| format!("Cannot {what} event {name:?}: {}", errors.join("; ")));
        if let Some(message) = &self.message {
            log::warn!("{message}");
        }
    }
}

/// The curve of the selected fan profile, as the Fan tab follows it.
fn selected_curve(settings: &Settings) -> FanController {
    let (_, curve) = settings.current_fan_profile();
    FanController::new(curve.clone(), settings.temperature_hysteresis_c as f32)
}

/// Switches the fan to curve mode with `controller`, or replaces the curve if already there.
fn follow_curve(fan: &mut FanControl, card: &Card, daemon: &mut Daemon, controller: FanController) {
    if fan.mode() == FanModeChoice::Curve {
        fan.set_curve(controller);
    } else {
        fan.set_mode(FanModeChoice::Curve, card, daemon, || controller);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use radeon_profile_core::events::{Event, Trigger};
    use radeon_profile_core::testing::FakeCard;

    /// Events without changes: nothing is sent to the daemon (the tests must not talk to a
    /// daemon that may be running on the machine).
    #[test]
    fn events_follow_the_settings_and_processes() {
        let fake = FakeCard::new("card0");
        let card = Card::open(&fake.sysfs(), "card0").unwrap();
        let proc = tempfile::tempdir().unwrap();
        let mut control = EventControl::new(Procfs::new(proc.path()));
        let mut fan = FanControl::default();
        let mut daemon = Daemon::default();

        let mut settings = Settings::default();
        settings.events.insert(
            "game".to_owned(),
            Event {
                trigger: Trigger::Binary,
                binary: "/usr/bin/game".to_owned(),
                ..Event::default()
            },
        );
        settings.events.insert(
            "hot".to_owned(),
            Event {
                temperature_c: 80,
                ..Event::default()
            },
        );
        control.sync(&settings);
        let readings = Readings {
            temp_edge_c: Some(85.0),
            ..Readings::default()
        };

        // Not checked until tracking is on.
        control.tick(&card, &readings, &mut fan, &mut daemon);
        assert_eq!(control.active(), None);
        settings.events_tracking = true;
        control.sync(&settings);
        control.tick(&card, &readings, &mut fan, &mut daemon);
        assert_eq!(control.active(), Some("hot"));
        control.revert(&card, &mut fan, &mut daemon);
        assert_eq!(control.active(), None);

        let game = proc.path().join("proc/1234");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("comm"), "game\n").unwrap();
        std::fs::write(game.join("cmdline"), "game\0--fullscreen\0").unwrap();
        control.tick(&card, &readings, &mut fan, &mut daemon);
        assert_eq!(control.active(), Some("game"));

        std::fs::remove_dir_all(&game).unwrap();
        control.tick(&card, &readings, &mut fan, &mut daemon);
        // "hot" was reverted by hand and its condition still holds: it stays off.
        assert_eq!(control.active(), None);
        assert_eq!(control.message, None);
        assert!(!daemon.is_connected());
    }
}
