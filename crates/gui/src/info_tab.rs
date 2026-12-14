//! The Info tab: card details, clock levels and connected displays.

use eframe::egui;
use radeon_profile_core::{Card, Connector, ConnectorStatus, DpmLevel, Info, Sysfs};

pub struct InfoTab {
    sysfs: Sysfs,
    /// Read when the tab is first shown and on Refresh (looking up monitor names reads a
    /// large file, so not at every frame).
    connectors: Option<Vec<Connector>>,
}

impl InfoTab {
    pub fn new(sysfs: Sysfs) -> Self {
        Self {
            sysfs,
            connectors: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, card: &Card, info: &Info) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.heading("Card");
            card_grid(ui, card, info);

            ui.add_space(12.0);
            ui.heading("Clock levels");
            ui.weak("The active level is highlighted.");
            clock_grid(ui, card);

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

fn clock_grid(ui: &mut egui::Ui, card: &Card) {
    let tables: [(&str, Vec<DpmLevel>); 5] = [
        ("GPU", card.dpm_sclk()),
        ("Memory", card.dpm_mclk()),
        ("Fabric", card.dpm_fclk()),
        ("SoC", card.dpm_socclk()),
        ("Display", card.dpm_dcefclk()),
    ];
    egui::Grid::new("clock levels")
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            for (name, levels) in tables {
                if levels.is_empty() {
                    continue;
                }
                ui.label(name);
                ui.horizontal(|ui| {
                    for level in levels {
                        let text = format!("{} MHz", level.mhz);
                        if level.active {
                            ui.strong(egui::RichText::new(text).underline());
                        } else {
                            ui.label(text);
                        }
                    }
                });
                ui.end_row();
            }
        });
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
