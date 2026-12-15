//! Events: settings applied while a condition holds, as in the Events tab of the C++ version
//! (`rpevent.h`, `tab_events.cpp`).
//!
//! An event is triggered when the temperature goes above a threshold or when a binary runs.
//! It can change the power profile, the power level and the fan (automatic, a fixed speed, or a
//! fan profile). Only one event is active at a time: while it is, no other event is checked.
//! When its condition no longer holds, the state from before the event is restored.
//!
//! This module holds the model and the decision ([`EventTracker`]); applying the changes is the
//! job of the caller.

use std::collections::{BTreeMap, BTreeSet};

use crate::power::PowerLevel;

/// Events by name, in the order they are checked (the C++ version keeps them in a `QMap`,
/// sorted by name).
pub type Events = BTreeMap<String, Event>;

/// What triggers an event (`tiggerType` in the settings, sic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Trigger {
    /// The temperature goes above [`Event::temperature_c`].
    #[default]
    Temperature,
    /// [`Event::binary`] runs.
    Binary,
}

impl Trigger {
    /// The value in the settings.
    pub fn code(self) -> u32 {
        match self {
            Self::Temperature => 0,
            Self::Binary => 1,
        }
    }

    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Temperature),
            1 => Some(Self::Binary),
            _ => None,
        }
    }
}

/// What an event does to the fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanAction {
    #[default]
    NoChange,
    /// The firmware controls the fan.
    Auto,
    /// [`Event::fan_percent`].
    Fixed,
    /// The fan profile [`Event::fan_profile`].
    Profile,
}

/// One event. Its name is the key of [`Events`].
///
/// The fields follow the C++ `RPEvent`, so that values not used by the current trigger or fan
/// action (the temperature of a binary event, for example) are kept when the settings are saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub enabled: bool,
    pub trigger: Trigger,
    /// Threshold of [`Trigger::Temperature`], in °C: the event starts above it.
    pub temperature_c: u32,
    /// Name or path of the binary of [`Trigger::Binary`], matched like `pidof` does.
    pub binary: String,
    /// Index of the power profile to select (`pp_power_profile_mode`).
    pub power_profile: Option<u32>,
    pub power_level: Option<PowerLevel>,
    pub fan: FanAction,
    /// Speed of [`FanAction::Fixed`], in percent.
    pub fan_percent: u32,
    /// Name of the fan profile of [`FanAction::Profile`].
    pub fan_profile: String,
    /// Attributes of the settings file that this version does not know, kept as they are.
    pub extra_attributes: Vec<(String, String)>,
}

impl Default for Event {
    fn default() -> Self {
        Self {
            enabled: true,
            trigger: Trigger::Temperature,
            temperature_c: 0,
            binary: String::new(),
            power_profile: None,
            power_level: None,
            fan: FanAction::NoChange,
            fan_percent: 0,
            fan_profile: String::new(),
            extra_attributes: Vec::new(),
        }
    }
}

/// Highest threshold, as in the spin box of the C++ version.
pub const MAX_TEMPERATURE_C: u32 = 99;

/// What the conditions of the events are checked against.
pub trait Conditions {
    /// The GPU temperature, `None` when it cannot be read.
    fn temperature_c(&self) -> Option<f32>;
    /// Whether `binary` runs.
    fn is_running(&mut self, binary: &str) -> bool;
}

impl Event {
    /// Whether the condition holds. `active` adds the hysteresis of the C++ version: an active
    /// temperature event ends only once the temperature is one degree below the threshold, so
    /// that it does not flap around it. `None` when the temperature is unknown.
    pub fn is_fulfilled(&self, conditions: &mut impl Conditions, active: bool) -> Option<bool> {
        match self.trigger {
            Trigger::Temperature => {
                // The C++ version compares whole degrees (the reading truncated to an integer).
                let temp = conditions.temperature_c()?.floor() as i64;
                let temp = if active { temp + 1 } else { temp };
                Some(temp > i64::from(self.temperature_c))
            }
            Trigger::Binary => {
                Some(!self.binary.trim().is_empty() && conditions.is_running(&self.binary))
            }
        }
    }

    /// Whether the event changes anything.
    pub fn has_actions(&self) -> bool {
        self.power_profile.is_some()
            || self.power_level.is_some()
            || self.fan != FanAction::NoChange
    }
}

/// A change decided by [`EventTracker::update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    /// Apply the event of this name, after saving the current state.
    Activate(String),
    /// The event of this name ended: restore the saved state.
    Revert(String),
}

/// Which event is active, and when to start or end one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventTracker {
    active: Option<String>,
    /// Events reverted by hand: not started again until their condition ends.
    suppressed: BTreeSet<String>,
}

impl EventTracker {
    /// The name of the active event.
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// One check, at every refresh, as `checkEvents` of the C++ version: while an event is
    /// active, only its condition is checked; otherwise the first enabled event (by name)
    /// whose condition holds starts.
    ///
    /// Unlike the C++ version, an active event that was disabled, renamed or removed ends.
    pub fn update(
        &mut self,
        events: &Events,
        conditions: &mut impl Conditions,
    ) -> Option<Transition> {
        if let Some(name) = &self.active {
            // Unknown temperature: keep the state until it is known again.
            if still_holds(events.get(name), conditions) {
                return None;
            }
            return self.active.take().map(Transition::Revert);
        }

        self.suppressed
            .retain(|name| still_holds(events.get(name), conditions));

        let (name, _) = events.iter().find(|(name, event)| {
            event.enabled
                && !self.suppressed.contains(*name)
                && event.is_fulfilled(conditions, false) == Some(true)
        })?;
        self.active = Some(name.clone());
        Some(Transition::Activate(name.clone()))
    }

    /// Ends the active event by hand (the Revert button). It does not start again until its
    /// condition has ended once: the C++ version started it again at the next check.
    pub fn revert(&mut self) -> Option<Transition> {
        let name = self.active.take()?;
        self.suppressed.insert(name.clone());
        Some(Transition::Revert(name))
    }
}

/// Whether an active event stays active: it exists, is enabled, and its condition (with the
/// hysteresis) holds or is unknown.
fn still_holds(event: Option<&Event>, conditions: &mut impl Conditions) -> bool {
    event.is_some_and(|event| event.enabled && event.is_fulfilled(conditions, true) != Some(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        temp: Option<f32>,
        running: Vec<&'static str>,
        process_checks: usize,
    }

    impl Fake {
        fn temp(temp: f32) -> Self {
            Self {
                temp: Some(temp),
                running: Vec::new(),
                process_checks: 0,
            }
        }
    }

    impl Conditions for Fake {
        fn temperature_c(&self) -> Option<f32> {
            self.temp
        }

        fn is_running(&mut self, binary: &str) -> bool {
            self.process_checks += 1;
            self.running.contains(&binary)
        }
    }

    fn temp_event(threshold: u32) -> Event {
        Event {
            temperature_c: threshold,
            power_level: Some(PowerLevel::High),
            ..Event::default()
        }
    }

    fn binary_event(binary: &str) -> Event {
        Event {
            trigger: Trigger::Binary,
            binary: binary.to_owned(),
            fan: FanAction::Fixed,
            fan_percent: 80,
            ..Event::default()
        }
    }

    fn activate(name: &str) -> Option<Transition> {
        Some(Transition::Activate(name.to_owned()))
    }

    fn revert(name: &str) -> Option<Transition> {
        Some(Transition::Revert(name.to_owned()))
    }

    #[test]
    fn temperature_with_one_degree_of_hysteresis() {
        let events = Events::from([("hot".to_owned(), temp_event(70))]);
        let mut tracker = EventTracker::default();
        let mut step = |temp: f32| tracker.update(&events, &mut Fake::temp(temp));

        // Above the threshold, in whole degrees.
        assert_eq!(step(70.0), None);
        assert_eq!(step(70.9), None);
        assert_eq!(step(71.0), activate("hot"));
        // Stays active down to the threshold itself...
        assert_eq!(step(72.0), None);
        assert_eq!(step(70.0), None);
        assert_eq!(step(71.0), None);
        assert_eq!(step(70.2), None);
        // ...and ends one degree below it.
        assert_eq!(step(69.9), revert("hot"));
        assert_eq!(step(70.0), None);
        assert_eq!(step(71.0), activate("hot"));
    }

    #[test]
    fn unknown_temperature_changes_nothing() {
        let events = Events::from([("hot".to_owned(), temp_event(50))]);
        let mut tracker = EventTracker::default();
        let mut unknown = Fake {
            temp: None,
            running: Vec::new(),
            process_checks: 0,
        };
        assert_eq!(tracker.update(&events, &mut unknown), None);
        assert_eq!(
            tracker.update(&events, &mut Fake::temp(60.0)),
            activate("hot")
        );
        assert_eq!(tracker.update(&events, &mut unknown), None);
        assert_eq!(tracker.active(), Some("hot"));
    }

    #[test]
    fn binary_trigger() {
        let events = Events::from([("game".to_owned(), binary_event("game.x86_64"))]);
        let mut tracker = EventTracker::default();
        let mut fake = Fake::temp(40.0);
        assert_eq!(tracker.update(&events, &mut fake), None);
        fake.running.push("game.x86_64");
        assert_eq!(tracker.update(&events, &mut fake), activate("game"));
        assert_eq!(tracker.update(&events, &mut fake), None);
        fake.running.clear();
        assert_eq!(tracker.update(&events, &mut fake), revert("game"));

        // An empty binary never matches.
        let empty = Events::from([("empty".to_owned(), binary_event(" "))]);
        fake.running.push(" ");
        assert_eq!(tracker.update(&empty, &mut fake), None);
    }

    #[test]
    fn first_enabled_event_by_name_wins_and_blocks_the_others() {
        let mut events = Events::from([
            (
                "a disabled".to_owned(),
                Event {
                    enabled: false,
                    ..temp_event(10)
                },
            ),
            ("b hot".to_owned(), temp_event(60)),
            ("c warm".to_owned(), temp_event(50)),
            ("d game".to_owned(), binary_event("game")),
        ]);
        let mut tracker = EventTracker::default();
        let mut fake = Fake::temp(55.0);
        fake.running.push("game");

        assert_eq!(tracker.update(&events, &mut fake), activate("c warm"));
        // While an event is active, the others are not checked, even a better match.
        fake.temp = Some(65.0);
        let checks = fake.process_checks;
        assert_eq!(tracker.update(&events, &mut fake), None);
        assert_eq!(fake.process_checks, checks);
        assert_eq!(tracker.active(), Some("c warm"));

        // Disabling or removing the active event ends it.
        events.get_mut("c warm").unwrap().enabled = false;
        assert_eq!(tracker.update(&events, &mut fake), revert("c warm"));
        assert_eq!(tracker.update(&events, &mut fake), activate("b hot"));
        events.remove("b hot");
        assert_eq!(tracker.update(&events, &mut fake), revert("b hot"));
        assert_eq!(tracker.update(&events, &mut fake), activate("d game"));
    }

    #[test]
    fn manual_revert_waits_for_the_condition_to_end() {
        let events = Events::from([
            ("hot".to_owned(), temp_event(70)),
            ("warm".to_owned(), temp_event(60)),
        ]);
        let mut tracker = EventTracker::default();
        assert_eq!(tracker.revert(), None);
        assert_eq!(
            tracker.update(&events, &mut Fake::temp(75.0)),
            activate("hot")
        );
        assert_eq!(tracker.revert(), revert("hot"));
        assert_eq!(tracker.active(), None);

        // The next event in line may start, but not the reverted one.
        assert_eq!(
            tracker.update(&events, &mut Fake::temp(75.0)),
            activate("warm")
        );
        assert_eq!(tracker.revert(), revert("warm"));
        assert_eq!(tracker.update(&events, &mut Fake::temp(75.0)), None);

        // Once "warm" has ended, it can start again.
        assert_eq!(tracker.update(&events, &mut Fake::temp(58.0)), None);
        assert_eq!(
            tracker.update(&events, &mut Fake::temp(65.0)),
            activate("warm")
        );
    }

    #[test]
    fn trigger_codes() {
        for trigger in [Trigger::Temperature, Trigger::Binary] {
            assert_eq!(Trigger::from_code(trigger.code()), Some(trigger));
        }
        assert_eq!(Trigger::from_code(2), None);
    }
}
