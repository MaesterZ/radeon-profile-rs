//! What the window shows and controls, updated by a worker thread.
//!
//! Reading the card and driving the fan must not depend on the window being drawn: a hidden or
//! minimised window may not get frames, and the fan curve must keep running. The worker reads
//! the card at every interval, applies the fan mode, keeps the daemon connection alive and asks
//! the window to repaint; the window only draws the model and changes it.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;
use radeon_profile_core::fan::FanController;
use radeon_profile_core::history::History;
use radeon_profile_core::{Card, FanMode, Readings};
use radeon_profile_protocol::Request;

use crate::daemon::Daemon;
use crate::events::EventControl;

pub struct Model {
    pub card: Card,
    pub history: History,
    pub daemon: Daemon,
    pub fan: FanControl,
    pub events: EventControl,
}

pub type SharedModel = Arc<Mutex<Model>>;

impl Model {
    pub fn new(card: Card) -> SharedModel {
        Arc::new(Mutex::new(Self {
            card,
            history: History::default(),
            daemon: Daemon::default(),
            fan: FanControl::default(),
            events: EventControl::default(),
        }))
    }

    /// One update: read the card, check the events, apply the fan mode, keep the daemon
    /// connection alive.
    pub fn update(&mut self) {
        let readings = self.card.read();
        self.events
            .tick(&self.card, &readings, &mut self.fan, &mut self.daemon);
        self.fan.tick(&self.card, &readings, &mut self.daemon);
        // A failed ping drops the connection; the fan control sees it at the next update.
        let _ = self.daemon.keep_alive();
        self.history.push(readings);
    }
}

/// Locks the model, even if a thread panicked while holding it.
pub fn lock(model: &SharedModel) -> MutexGuard<'_, Model> {
    model
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The context of the open window, if any, to wake it up from other threads. The window can be
/// closed (to the tray) and opened again, so the context changes.
#[derive(Clone, Default)]
pub struct Repaint(Arc<Mutex<Option<egui::Context>>>);

impl Repaint {
    pub fn set(&self, ctx: Option<egui::Context>) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ctx;
    }

    /// Asks the open window, if any, to draw a new frame.
    pub fn request(&self) {
        if let Some(ctx) = &*self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            ctx.request_repaint();
        }
    }
}

/// Updates the model every `interval`, then calls `after_update` (which repaints the window and
/// refreshes the tray), until the process exits. Runs whether the window is open or not.
pub fn spawn_worker(
    model: SharedModel,
    interval: Duration,
    after_update: impl Fn(&Model) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("monitor".to_owned())
        .spawn(move || {
            loop {
                let start = Instant::now();
                {
                    let mut model = lock(&model);
                    model.update();
                    after_update(&model);
                }
                std::thread::sleep(interval.saturating_sub(start.elapsed()));
            }
        });
    if let Err(err) = spawned {
        log::error!("cannot start the monitoring thread: {err}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanModeChoice {
    Auto,
    Fixed,
    Curve,
}

/// The fan mode chosen in the window, applied at each update.
pub struct FanControl {
    mode: FanModeChoice,
    fixed_percent: u32,
    fixed_pending: bool,
    controller: Option<FanController>,
    pub message: Option<String>,
}

impl Default for FanControl {
    fn default() -> Self {
        Self {
            mode: FanModeChoice::Auto,
            fixed_percent: 50,
            fixed_pending: false,
            controller: None,
            message: None,
        }
    }
}

impl FanControl {
    pub fn mode(&self) -> FanModeChoice {
        self.mode
    }

    pub fn fixed_percent(&self) -> u32 {
        self.fixed_percent
    }

    /// Switches mode. Fixed and curve modes take manual control through the daemon;
    /// `curve` gives the curve to follow.
    pub fn set_mode(
        &mut self,
        mode: FanModeChoice,
        card: &Card,
        daemon: &mut Daemon,
        curve: impl FnOnce() -> FanController,
    ) {
        if mode == self.mode {
            return;
        }
        let fan_mode = if mode == FanModeChoice::Auto {
            FanMode::Auto
        } else {
            FanMode::Manual
        };
        let request = Request::SetFanMode {
            card: card.name().to_owned(),
            mode: fan_mode,
        };
        match daemon.request(&request) {
            Ok(()) => {
                self.mode = mode;
                self.message = None;
                self.fixed_pending = mode == FanModeChoice::Fixed;
                self.controller = (mode == FanModeChoice::Curve).then(curve);
            }
            Err(err) => self.message = Some(err),
        }
    }

    /// The speed of the fixed mode, applied at the next update.
    pub fn set_fixed_percent(&mut self, percent: u32) {
        self.fixed_percent = percent.min(100);
        self.fixed_pending = true;
    }

    /// Replaces the curve followed in curve mode (after the profile or hysteresis changed).
    pub fn set_curve(&mut self, controller: FanController) {
        if self.mode == FanModeChoice::Curve {
            self.controller = Some(controller);
        }
    }

    fn tick(&mut self, card: &Card, readings: &Readings, daemon: &mut Daemon) {
        if self.mode != FanModeChoice::Auto && !daemon.is_connected() {
            // The connection dropped: the daemon gave the fan back to the firmware.
            self.back_to_auto(
                daemon
                    .error()
                    .unwrap_or("the connection to the daemon was lost")
                    .to_owned(),
            );
            return;
        }
        let percent = match self.mode {
            FanModeChoice::Auto => None,
            FanModeChoice::Fixed => {
                std::mem::take(&mut self.fixed_pending).then_some(self.fixed_percent as f32)
            }
            FanModeChoice::Curve => {
                match (
                    &mut self.controller,
                    readings.temp_edge_c.or(readings.temp_junction_c),
                ) {
                    (Some(controller), Some(temp)) => controller.update(temp),
                    // No temperature: be safe.
                    (_, None) => Some(100.0),
                    (None, Some(_)) => None,
                }
            }
        };
        let Some(pwm) = percent.and_then(|p| card.pwm_for_percent(p)) else {
            return;
        };
        let request = Request::SetFanPwm {
            card: card.name().to_owned(),
            pwm,
        };
        if let Err(err) = daemon.request(&request) {
            self.back_to_auto(err);
        }
    }

    fn back_to_auto(&mut self, reason: String) {
        self.mode = FanModeChoice::Auto;
        self.controller = None;
        self.message = Some(format!("Fan back to automatic: {reason}"));
    }
}
