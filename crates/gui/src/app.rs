//! The main window: card details, then the Monitor, Fan, Power, Events, Info and Launch tabs.

use std::time::Duration;

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use radeon_profile_core::history::{Metric, Unit};
use radeon_profile_core::{Card, Info, Limits, Readings, Sysfs};

use crate::events_tab::EventsTab;
use crate::fan_tab::{Config, FanTab};
use crate::info_tab::InfoTab;
use crate::launch_tab::LaunchTab;
use crate::model::{self, Model, SharedModel};
use crate::power_tab::PowerTab;

/// The graphs, each with the metrics it draws. Metrics of one graph share a unit.
const GRAPHS: [(&str, &[Metric]); 4] = [
    (
        "Temperature",
        &[Metric::TempEdge, Metric::TempJunction, Metric::TempMem],
    ),
    ("Clocks", &[Metric::GpuClock, Metric::MemClock]),
    (
        "Load",
        &[
            Metric::GpuBusy,
            Metric::MemBusy,
            Metric::FanPercent,
            Metric::VramPercent,
        ],
    ),
    ("Power", &[Metric::Power]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Monitor,
    Fan,
    Power,
    Events,
    Info,
    Launch,
}

pub struct App {
    model: SharedModel,
    info: Info,
    limits: Limits,
    tab: Tab,
    config: Config,
    fan: FanTab,
    power: PowerTab,
    events: EventsTab,
    info_tab: InfoTab,
    launch: LaunchTab,
}

/// Opens the window and runs until it is closed.
pub fn run(card: Card, config: Config) -> anyhow::Result<()> {
    let interval = Duration::from_secs_f64(config.settings.update_interval_s);
    let app = App {
        info: card.info(),
        limits: card.limits(),
        model: Model::new(card),
        tab: initial_tab(),
        fan: FanTab::new(&config.settings),
        config,
        power: PowerTab::default(),
        events: EventsTab::default(),
        info_tab: InfoTab::new(Sysfs::system()),
        launch: LaunchTab::default(),
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Radeon Profile")
        .with_app_id("radeon-profile")
        .with_inner_size([1100.0, 760.0])
        .with_min_inner_size([640.0, 480.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!("../../../dist/radeon-profile.png")) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(err) => log::warn!("cannot load the window icon: {err}"),
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Radeon Profile",
        options,
        Box::new(move |cc| {
            model::spawn_worker(app.model.clone(), interval, cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    )
    .map_err(|err| anyhow::anyhow!("cannot open the window: {err}"))
}

/// The tab shown first: `RADEON_PROFILE_TAB=fan`, `power`, `events`, `info` or `launch` opens
/// another one (handy to take screenshots without clicking).
fn initial_tab() -> Tab {
    match std::env::var("RADEON_PROFILE_TAB").as_deref() {
        Ok("fan") => Tab::Fan,
        Ok("power") => Tab::Power,
        Ok("events") => Tab::Events,
        Ok("info") => Tab::Info,
        Ok("launch") => Tab::Launch,
        _ => Tab::Monitor,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let shared = self.model.clone();
        let mut guard = model::lock(&shared);
        let model = &mut *guard;
        // The worker checks the events with the settings of the window.
        model.events.sync(&self.config.settings);

        egui::Panel::top("card").show(ui, |ui| {
            header(ui, model, &self.info);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Monitor, "Monitor");
                ui.selectable_value(&mut self.tab, Tab::Fan, "Fan");
                ui.selectable_value(&mut self.tab, Tab::Power, "Power");
                ui.selectable_value(&mut self.tab, Tab::Events, "Events");
                ui.selectable_value(&mut self.tab, Tab::Info, "Info");
                ui.selectable_value(&mut self.tab, Tab::Launch, "Launch");
            });
            ui.add_space(2.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| status(ui, model));

        match self.tab {
            Tab::Monitor => {
                egui::Panel::left("values")
                    .resizable(true)
                    .default_size(330.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| values(ui, model));
                    });
                egui::CentralPanel::default().show(ui, |ui| graphs(ui, model));
            }
            Tab::Fan => {
                egui::CentralPanel::default().show(ui, |ui| {
                    self.fan.ui(ui, model, &mut self.config);
                });
            }
            Tab::Power => {
                egui::CentralPanel::default().show(ui, |ui| {
                    self.power.ui(
                        ui,
                        &model.card,
                        &self.limits,
                        model.history.latest(),
                        &mut model.daemon,
                    );
                });
            }
            Tab::Events => {
                egui::CentralPanel::default().show(ui, |ui| {
                    self.events.ui(ui, model, &mut self.config);
                });
            }
            Tab::Info => {
                egui::CentralPanel::default().show(ui, |ui| {
                    self.info_tab.ui(ui, &model.card, &self.info);
                });
            }
            Tab::Launch => {
                egui::CentralPanel::default().show(ui, |ui| {
                    self.launch.ui(ui, &shared, &mut self.config);
                });
            }
        }
        self.launch.handle_close(ui.ctx());
        self.launch.quit_question(ui.ctx());
    }
}

fn status(ui: &mut egui::Ui, model: &Model) {
    ui.horizontal(|ui| {
        let daemon = match model.daemon.error() {
            Some(err) => err.to_owned(),
            None if model.daemon.is_connected() => "Daemon: connected".to_owned(),
            None => "Daemon: not connected (only needed to change settings)".to_owned(),
        };
        ui.weak(daemon);
        if let Some(event) = model.events.active() {
            ui.separator();
            ui.label(format!("Event active: {event}"));
        }
    });
}

fn header(ui: &mut egui::Ui, model: &Model, info: &Info) {
    let card = &model.card;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.heading(card.model().unwrap_or("AMD GPU"));
        ui.label(card.name());
    });
    let mut details = Vec::new();
    if let Some(slot) = card.pci_slot() {
        details.push(format!("PCI {slot}"));
    }
    if let Some(total) = info.vram_total_mib {
        let vendor = info
            .vram_vendor
            .as_ref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default();
        details.push(format!("{total} MiB{vendor} VRAM"));
    }
    if let Some(level) = card.dpm_pcie().iter().find(|l| l.active) {
        details.push(format!("PCIe {} x{}", level.speed, level.lanes));
    }
    if let Some(vbios) = &info.vbios_version {
        details.push(format!("VBIOS {vbios}"));
    }
    if let Some(level) = model.history.latest().and_then(|r| r.power_level) {
        details.push(format!("power level {level}"));
    }
    ui.label(details.join("   ·   "));
    ui.add_space(4.0);
}

fn values(ui: &mut egui::Ui, model: &Model) {
    ui.add_space(4.0);
    egui::Grid::new("values")
        .striped(true)
        .num_columns(5)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.strong("");
            ui.strong("Now");
            ui.strong("Min");
            ui.strong("Max");
            ui.strong("");
            ui.end_row();
            for metric in Metric::ALL {
                let Some(stats) = model.history.stats(metric) else {
                    continue;
                };
                let unit = metric.unit();
                ui.label(metric.label());
                let now = now_text(metric, model.history.latest());
                let min = format_value(stats.min, unit);
                let max = format_value(stats.max, unit);
                for text in [now, min, max] {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.monospace(text);
                    });
                }
                ui.label(unit.symbol());
                ui.end_row();
            }
        });
}

fn graphs(ui: &mut egui::Ui, model: &Model) {
    let history = &model.history;
    let graphs: Vec<_> = GRAPHS
        .iter()
        .filter(|(_, metrics)| metrics.iter().any(|&m| history.stats(m).is_some()))
        .collect();
    if graphs.is_empty() {
        ui.label("No values to draw yet.");
        return;
    }

    let spacing = ui.spacing().item_spacing.y;
    let height =
        (ui.available_height() - spacing * (graphs.len() as f32 - 1.0)) / graphs.len() as f32;
    let window = history.window().as_secs_f64();
    let latest = GRAPHS
        .iter()
        .flat_map(|(_, metrics)| metrics.iter())
        .filter_map(|&m| history.series(m).last().map(|p| p[0]))
        .fold(0.0, f64::max);
    let x_range = (latest - window).max(0.0)..=latest.max(10.0);
    let link = egui::Id::unique("time axis");

    let count = graphs.len();
    for (index, (title, metrics)) in graphs.into_iter().enumerate() {
        let unit = metrics[0].unit();
        let mut plot = Plot::new(*title)
            // Same axis width everywhere, so the time axes line up.
            .y_axis_min_width(60.0)
            .height(height.max(80.0))
            .legend(Legend::default())
            .link_axis(link, [true, false])
            .link_cursor(link, [true, false])
            .allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .y_axis_label(format!("{title} ({unit})"))
            .include_y(0.0);
        if unit == Unit::Percent {
            plot = plot.include_y(100.0);
        }
        if index + 1 == count {
            plot = plot.x_axis_label("Time (s)");
        }
        plot.show(ui, |plot_ui| {
            plot_ui.set_plot_bounds_x(x_range.clone());
            for &metric in *metrics {
                let points = history.series(metric);
                if !points.is_empty() {
                    plot_ui.line(Line::new(line_name(metric), PlotPoints::from(points)));
                }
            }
        });
    }
}

/// Legend entry: the label without the words the graph title already says.
fn line_name(metric: Metric) -> &'static str {
    match metric {
        Metric::TempEdge => "Edge",
        Metric::TempJunction => "Junction",
        Metric::TempMem => "Memory",
        Metric::GpuClock => "GPU",
        Metric::MemClock => "Memory",
        Metric::GpuBusy => "GPU",
        Metric::MemBusy => "Memory controller",
        Metric::FanPercent => "Fan",
        Metric::VramPercent => "VRAM",
        other => other.label(),
    }
}

/// The current value of `metric`: "off" for the voltage while the graphics engine is powered
/// off, a dash when the last reading has no value.
fn now_text(metric: Metric, latest: Option<&Readings>) -> String {
    match latest {
        Some(r) => match metric.value(r) {
            Some(value) => format_value(value, metric.unit()),
            None if metric == Metric::GpuVoltage && r.gfx_off => "off".to_owned(),
            None => "–".to_owned(),
        },
        None => "–".to_owned(),
    }
}

fn format_value(value: f64, unit: Unit) -> String {
    match unit {
        Unit::Celsius | Unit::Watt => format!("{value:.1}"),
        _ => format!("{value:.0}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphs_share_a_unit() {
        for (title, metrics) in GRAPHS {
            assert!(
                metrics.iter().all(|m| m.unit() == metrics[0].unit()),
                "{title}"
            );
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(format_value(45.04, Unit::Celsius), "45.0");
        assert_eq!(format_value(2815.4, Unit::Megahertz), "2815");
    }

    #[test]
    fn now_column() {
        let off = Readings {
            gfx_off: true,
            temp_edge_c: Some(39.0),
            ..Readings::default()
        };
        assert_eq!(now_text(Metric::GpuVoltage, Some(&off)), "off");
        assert_eq!(now_text(Metric::TempEdge, Some(&off)), "39.0");
        assert_eq!(now_text(Metric::Power, Some(&off)), "–");
        assert_eq!(now_text(Metric::GpuVoltage, None), "–");
    }
}
