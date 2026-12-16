//! The icon in the system tray, through the StatusNotifierItem D-Bus protocol (KDE, GNOME with
//! the AppIndicator extension, and most other desktops).
//!
//! The tray runs on its own thread. Its menu sends [`Command`]s to the window, which applies
//! them at its next frame, or, while the window is closed, to the main thread, which applies them
//! itself. The tray shows a [`TrayState`] that the monitoring thread refreshes at every update.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use radeon_profile_core::PowerLevel;

use crate::model::{FanModeChoice, Model, Repaint};

/// What the tray menu asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Left click on the icon: close the window to the tray, or open it.
    ToggleWindow,
    ShowWindow,
    Fan(FanModeChoice),
    PowerLevel(PowerLevel),
    CloseToTray(bool),
    StartMinimized(bool),
    Quit,
}

/// Fan modes in the order of the menu.
const FAN_MODES: [FanModeChoice; 3] = [
    FanModeChoice::Auto,
    FanModeChoice::Fixed,
    FanModeChoice::Curve,
];

/// Power levels offered in the menu, as in the C++ version.
const POWER_LEVELS: [PowerLevel; 3] = [PowerLevel::Auto, PowerLevel::Low, PowerLevel::High];

/// What the tray shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayState {
    pub window_open: bool,
    /// `None` when the card has no fan control.
    pub fan: Option<FanModeChoice>,
    pub fixed_percent: u32,
    pub fan_profile: String,
    pub power_level: Option<PowerLevel>,
    pub close_to_tray: bool,
    pub start_minimized: bool,
    /// One line with the main readings, for the tooltip.
    pub summary: String,
    pub active_event: Option<String>,
}

impl TrayState {
    /// Refreshes what comes from the model.
    pub fn update_from(&mut self, model: &Model) {
        self.fan = model.card.has_fan_control().then(|| model.fan.mode());
        self.fixed_percent = model.fan.fixed_percent();
        self.active_event = model.events.active().map(str::to_owned);
        let Some(r) = model.history.latest() else {
            return;
        };
        self.power_level = r.power_level;
        let mut parts = Vec::new();
        if let Some(t) = r.temp_edge_c {
            parts.push(format!("{t:.0} °C"));
        }
        if let Some(mhz) = r.gpu_clock_mhz {
            parts.push(format!("GPU {mhz} MHz"));
        }
        if let Some(load) = r.gpu_busy_percent {
            parts.push(format!("load {load} %"));
        }
        if let Some(fan) = r.fan_percent {
            parts.push(format!("fan {fan:.0} %"));
        }
        if let Some(w) = r.power_w {
            parts.push(format!("{w:.0} W"));
        }
        self.summary = parts.join(" · ");
    }
}

struct Tray {
    state: TrayState,
    sender: Sender<Command>,
    repaint: Repaint,
    icons: Vec<ksni::Icon>,
    /// Cleared when the tray host goes away, so closing the window quits again.
    available: Arc<AtomicBool>,
}

impl Tray {
    fn send(&self, command: Command) {
        if self.sender.send(command).is_err() {
            log::debug!("the window is gone, tray command dropped");
        }
        self.repaint.request();
    }
}

impl ksni::Tray for Tray {
    // Left click opens or closes the window; right click shows the menu.
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "radeon-profile".to_owned()
    }

    fn title(&self) -> String {
        "Radeon Profile".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let mut description = self.state.summary.clone();
        if let Some(event) = &self.state.active_event {
            description.push_str(&format!("\nEvent active: {event}"));
        }
        ksni::ToolTip {
            title: "Radeon Profile".to_owned(),
            description,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Command::ToggleWindow);
    }

    fn watcher_online(&self) {
        log::info!("the system tray is back");
        self.available.store(true, Ordering::Relaxed);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        // Without a tray, a hidden window could not be opened again: show it.
        log::warn!("the system tray went away ({reason:?}); showing the window");
        self.available.store(false, Ordering::Relaxed);
        self.send(Command::ShowWindow);
        true
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let state = &self.state;
        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: if state.window_open {
                    "Hide window"
                } else {
                    "Show window"
                }
                .to_owned(),
                activate: Box::new(|tray: &mut Self| tray.send(Command::ToggleWindow)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];

        if let Some(mode) = state.fan {
            let labels = [
                "Automatic".to_owned(),
                format!("Fixed speed ({} %)", state.fixed_percent),
                format!("Curve ({})", state.fan_profile),
            ];
            items.push(
                SubMenu {
                    label: "Fan".to_owned(),
                    submenu: vec![
                        RadioGroup {
                            selected: FAN_MODES.iter().position(|m| *m == mode).unwrap_or(0),
                            select: Box::new(|tray: &mut Self, index| {
                                if let Some(mode) = FAN_MODES.get(index) {
                                    tray.send(Command::Fan(*mode));
                                }
                            }),
                            options: labels
                                .into_iter()
                                .map(|label| RadioItem {
                                    label,
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(
            SubMenu {
                label: "Power level".to_owned(),
                submenu: vec![
                    RadioGroup {
                        // An index past the options selects none (manual, profile_peak...).
                        selected: state
                            .power_level
                            .and_then(|level| POWER_LEVELS.iter().position(|l| *l == level))
                            .unwrap_or(POWER_LEVELS.len()),
                        select: Box::new(|tray: &mut Self, index| {
                            if let Some(level) = POWER_LEVELS.get(index) {
                                tray.send(Command::PowerLevel(*level));
                            }
                        }),
                        options: POWER_LEVELS
                            .iter()
                            .map(|level| RadioItem {
                                label: level.to_string(),
                                ..Default::default()
                            })
                            .collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        items.extend([
            MenuItem::Separator,
            CheckmarkItem {
                label: "Close window to tray".to_owned(),
                checked: state.close_to_tray,
                activate: Box::new(|tray: &mut Self| {
                    tray.send(Command::CloseToTray(!tray.state.close_to_tray));
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Start minimized".to_owned(),
                checked: state.start_minimized,
                activate: Box::new(|tray: &mut Self| {
                    tray.send(Command::StartMinimized(!tray.state.start_minimized));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".to_owned(),
                activate: Box::new(|tray: &mut Self| tray.send(Command::Quit)),
                ..Default::default()
            }
            .into(),
        ]);
        items
    }
}

/// The running tray icon.
pub struct TrayIcon {
    handle: Handle<Tray>,
    available: Arc<AtomicBool>,
    /// What the tray shows, to send only changes.
    shown: Mutex<TrayState>,
}

impl TrayIcon {
    /// Shows the icon. `None` when the desktop has no system tray (or D-Bus is unreachable):
    /// the window then quits when closed, as without the tray.
    pub fn spawn(state: TrayState, sender: Sender<Command>, repaint: Repaint) -> Option<Self> {
        let available = Arc::new(AtomicBool::new(true));
        let tray = Tray {
            state: state.clone(),
            sender,
            repaint,
            icons: icons(),
            available: available.clone(),
        };
        match tray.spawn() {
            Ok(handle) => Some(Self {
                handle,
                available,
                shown: Mutex::new(state),
            }),
            Err(err) => {
                log::warn!("no system tray icon: {err}");
                None
            }
        }
    }

    /// Whether a tray host shows the icon, so that a hidden window can be opened again.
    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed) && !self.handle.is_closed()
    }

    /// Changes what the tray shows. Does nothing when nothing changed: every update of the
    /// tray service is sent to the tray host over D-Bus.
    pub fn update(&self, change: impl FnOnce(&mut TrayState)) {
        let mut shown = self
            .shown
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = shown.clone();
        change(&mut shown);
        if *shown != before {
            let state = shown.clone();
            self.handle.update(|tray| tray.state = state);
        }
    }
}

/// The application icon at the sizes trays use, in the ARGB format of the protocol.
fn icons() -> Vec<ksni::Icon> {
    let png = include_bytes!("../../../dist/radeon-profile.png");
    let image = match eframe::icon_data::from_png_bytes(png) {
        Ok(image) => image,
        Err(err) => {
            log::warn!("cannot load the tray icon: {err}");
            return Vec::new();
        }
    };
    [64, 32]
        .into_iter()
        .filter_map(|size| downscale(&image.rgba, image.width, image.height, size))
        .collect()
}

/// Averages `rgba` (`width` × `height`) down to `size` × `size`, as ARGB32 in network order.
fn downscale(rgba: &[u8], width: u32, height: u32, size: u32) -> Option<ksni::Icon> {
    if size == 0 || width < size || height < size || rgba.len() != (width * height * 4) as usize {
        return None;
    }
    let (step_x, step_y) = (width / size, height / size);
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 4];
            for sy in 0..step_y {
                for sx in 0..step_x {
                    let i = (((y * step_y + sy) * width + x * step_x + sx) * 4) as usize;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(rgba[i + channel]);
                    }
                }
            }
            let n = step_x * step_y;
            let [r, g, b, a] = sum.map(|total| (total / n) as u8);
            data.extend_from_slice(&[a, r, g, b]);
        }
    }
    Some(ksni::Icon {
        width: size as i32,
        height: size as i32,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_to_argb() {
        // 2×2 image: red, green, blue, white, all opaque → one pixel.
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let icon = downscale(&rgba, 2, 2, 1).unwrap();
        assert_eq!((icon.width, icon.height), (1, 1));
        assert_eq!(icon.data, vec![255, 127, 127, 127]);
        assert!(downscale(&rgba, 2, 2, 4).is_none());
        assert!(downscale(&rgba[..4], 2, 2, 1).is_none());
    }

    #[test]
    fn application_icon_loads() {
        let icons = icons();
        assert_eq!(icons.len(), 2);
        assert_eq!(icons[0].data.len(), 64 * 64 * 4);
    }
}
