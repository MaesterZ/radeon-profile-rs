//! The Info tab: card details, clock levels and connected displays.

use std::time::{Duration, Instant};

use eframe::egui;
use radeon_profile_core::{
    Card, ClockNow, Connector, ConnectorStatus, DpmLevel, DpmTracker, Info, Sysfs,
};

pub struct InfoTab {
    sysfs: Sysfs,
    /// Read when the tab is first shown and on Refresh (looking up monitor names reads a
    /// large file, so not at every frame).
    connectors: Option<Vec<Connector>>,
    /// The levels of each clock of [`CLOCKS`], kept between reads so the rows do not jump.
    clocks: [DpmTracker; CLOCKS.len()],
    /// Where each clock was at the last read; `None` when the card does not list it.
    now: [Option<ClockNow>; CLOCKS.len()],
    /// The clocks are read every `interval`, not at every frame: the window redraws on every
    /// mouse move, and at idle the GPU clock changes several times a second.
    interval: Duration,
    last_read: Option<Instant>,
}

/// Reads the levels of one clock.
type ReadLevels = fn(&Card) -> Vec<DpmLevel>;

/// The clocks of the "Clock levels" table.
const CLOCKS: [(&str, ReadLevels); 5] = [
    ("GPU", Card::dpm_sclk),
    ("Memory", Card::dpm_mclk),
    ("Fabric", Card::dpm_fclk),
    ("SoC", Card::dpm_socclk),
    ("Display", Card::dpm_dcefclk),
];

impl InfoTab {
    pub fn new(sysfs: Sysfs, interval: Duration) -> Self {
        Self {
            sysfs,
            connectors: None,
            clocks: Default::default(),
            now: [None; CLOCKS.len()],
            interval,
            last_read: None,
        }
    }

    /// Reads the clock levels when the interval has passed, and asks for a frame when the next
    /// read is due.
    fn read_clocks(&mut self, ctx: &egui::Context, card: &Card) {
        let due = self
            .last_read
            .is_none_or(|last| last.elapsed() >= self.interval);
        if due {
            for (((_, read), tracker), now) in CLOCKS
                .iter()
                .zip(self.clocks.iter_mut())
                .zip(self.now.iter_mut())
            {
                *now = tracker.update(&read(card));
            }
            self.last_read = Some(Instant::now());
        }
        let since = self.last_read.map_or(Duration::ZERO, |last| last.elapsed());
        ctx.request_repaint_after(self.interval.saturating_sub(since));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, card: &Card, info: &Info) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.heading("Card");
            card_grid(ui, card, info);

            ui.add_space(12.0);
            ui.heading("Clock levels");
            ui.weak(format!(
                "The current level is highlighted. Read every {} s.",
                self.interval.as_secs_f64()
            ));
            self.read_clocks(ui.ctx(), card);
            clock_grid(ui, &self.clocks, &self.now);

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.heading("Displays");
                if ui.button("Refresh").clicked() {
                    self.connectors = None;
                }
            });
            let connectors = self
                .connectors
                .get_or_insert_with(|| card.connectors(&self.sysfs));
            displays(ui, connectors);
        });
    }
}

fn card_grid(ui: &mut egui::Ui, card: &Card, info: &Info) {
    egui::Grid::new("card info")
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            let mut row = |name: &str, value: String| {
                ui.label(name);
                ui.label(value);
                ui.end_row();
            };
            row("Model", card.model().unwrap_or("unknown").to_owned());
            row("Card", card.name().to_owned());
            if let Some(slot) = card.pci_slot() {
                row("PCI slot", slot.to_owned());
            }
            if let Some((vendor, device)) = card.pci_id() {
                row("PCI ID", format!("{vendor:04x}:{device:04x}"));
            }
            if let Some(vbios) = &info.vbios_version {
                row("VBIOS", vbios.clone());
            }
            if let Some(total) = info.vram_total_mib {
                let vendor = info
                    .vram_vendor
                    .as_ref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default();
                row("VRAM", format!("{total} MiB{vendor}"));
            }
            if let Some(link) = &info.pcie_link {
                row("PCIe link (bus)", format!("{} x{}", link.speed, link.width));
            }
            let pcie = card.dpm_pcie();
            if !pcie.is_empty() {
                let levels: Vec<String> = pcie
                    .iter()
                    .map(|l| {
                        let text = format!("{} x{}", l.speed, l.lanes);
                        if l.active { format!("[{text}]") } else { text }
                    })
                    .collect();
                row("PCIe levels", levels.join("   "));
            }
        });
}

fn clock_grid(
    ui: &mut egui::Ui,
    trackers: &[DpmTracker; CLOCKS.len()],
    now: &[Option<ClockNow>; CLOCKS.len()],
) {
    egui::Grid::new("clock levels")
        .num_columns(3)
        .striped(true)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            for (((name, _), tracker), now) in CLOCKS.iter().zip(trackers).zip(now) {
                let Some(now) = *now else {
                    continue;
                };
                ui.label(*name);
                let levels = tracker.levels();
                ui.horizontal(|ui| {
                    for (index, mhz) in levels.iter().enumerate() {
                        let text = format!("{mhz} MHz");
                        if tracker.is_current(index, now) {
                            ui.strong(egui::RichText::new(text).underline());
                        } else {
                            ui.label(text);
                        }
                    }
                });
                ui.weak(now_text(now, &levels));
                ui.end_row();
            }
        });
}

/// The "now" column: asleep, at a level, or the clock between two levels.
fn now_text(now: ClockNow, levels: &[u32]) -> String {
    match now {
        ClockNow::Sleep => "asleep".to_owned(),
        ClockNow::Level(index) => levels
            .get(index)
            .map_or_else(String::new, |mhz| format!("now {mhz} MHz")),
        ClockNow::Between(mhz) => format!("now {mhz} MHz"),
    }
}

fn displays(ui: &mut egui::Ui, connectors: &[Connector]) {
    if connectors.is_empty() {
        ui.label("No display connectors.");
        return;
    }
    egui::Grid::new("displays")
        .num_columns(5)
        .striped(true)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            for header in ["Connector", "Status", "Monitor", "Native mode", "Size"] {
                ui.strong(header);
            }
            ui.end_row();
            for c in connectors {
                ui.label(&c.name);
                ui.label(match (c.status, c.enabled) {
                    (ConnectorStatus::Connected, true) => "connected",
                    (ConnectorStatus::Connected, false) => "connected, off",
                    (ConnectorStatus::Disconnected, _) => "disconnected",
                    (ConnectorStatus::Unknown, _) => "unknown",
                });
                let monitor = c.monitor.as_ref();
                ui.label(monitor.map(|m| m.display_name()).unwrap_or_default());
                ui.label(
                    monitor
                        .and_then(|m| m.preferred_mode)
                        .map(|t| format!("{}x{} @ {:.2} Hz", t.width, t.height, t.refresh_hz))
                        .unwrap_or_default(),
                );
                ui.label(
                    monitor
                        .and_then(|m| Some((m.size_mm?, m.diagonal_inches()?)))
                        .map(|((w, h), d)| format!("{w} x {h} mm ({d:.1}\")"))
                        .unwrap_or_default(),
                );
                ui.end_row();
            }
        });
}
