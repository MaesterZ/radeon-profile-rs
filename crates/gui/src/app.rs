//! The main window: card details, current values and graphs.

use std::time::{Duration, Instant};

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use radeon_profile_core::history::{History, Metric, Unit};
use radeon_profile_core::{Card, Info};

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

pub struct App {
    card: Card,
    info: Info,
    history: History,
    interval: Duration,
    last_read: Option<Instant>,
}

/// Opens the window and runs until it is closed.
pub fn run(card: Card, interval_s: f64) -> anyhow::Result<()> {
    let app = App {
        info: card.info(),
        card,
        history: History::default(),
        interval: Duration::from_secs_f64(interval_s),
        last_read: None,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Radeon Profile")
            .with_app_id("radeon-profile")
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native("Radeon Profile", options, Box::new(|_cc| Ok(Box::new(app))))
        .map_err(|err| anyhow::anyhow!("cannot open the window: {err}"))
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let due = self
            .last_read
            .is_none_or(|last| now.duration_since(last) >= self.interval);
        if due {
            self.history.push(self.card.read());
            self.last_read = Some(now);
        }
        let next = self.last_read.map_or(Duration::ZERO, |last| {
            self.interval.saturating_sub(now.duration_since(last))
        });
        ctx.request_repaint_after(next);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("card").show(ui, |ui| self.header(ui));
        egui::Panel::left("values")
            .resizable(true)
            .default_size(330.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.values(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| self.graphs(ui));
    }
}

impl App {
    fn header(&self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.heading(self.card.model().unwrap_or("AMD GPU"));
            ui.label(self.card.name());
        });
        let mut details = Vec::new();
        if let Some(slot) = self.card.pci_slot() {
            details.push(format!("PCI {slot}"));
        }
        if let Some(total) = self.info.vram_total_mib {
            let vendor = self
                .info
                .vram_vendor
                .as_ref()
                .map(|v| format!(" {v}"))
                .unwrap_or_default();
            details.push(format!("{total} MiB{vendor} VRAM"));
        }
        if let Some(level) = self.card.dpm_pcie().iter().find(|l| l.active) {
            details.push(format!("PCIe {} x{}", level.speed, level.lanes));
        }
        if let Some(vbios) = &self.info.vbios_version {
            details.push(format!("VBIOS {vbios}"));
        }
        if let Some(level) = self.history.latest().and_then(|r| r.power_level) {
            details.push(format!("power level {level}"));
        }
        ui.label(details.join("   ·   "));
        ui.add_space(4.0);
    }

    fn values(&self, ui: &mut egui::Ui) {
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
                    let Some(stats) = self.history.stats(metric) else {
                        continue;
                    };
                    let unit = metric.unit();
                    ui.label(metric.label());
                    for value in [stats.last, stats.min, stats.max] {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.monospace(format_value(value, unit));
                        });
                    }
                    ui.label(unit.symbol());
                    ui.end_row();
                }
            });
    }

    fn graphs(&self, ui: &mut egui::Ui) {
        let graphs: Vec<_> = GRAPHS
            .iter()
            .filter(|(_, metrics)| metrics.iter().any(|&m| self.history.stats(m).is_some()))
            .collect();
        if graphs.is_empty() {
            ui.label("No values to draw yet.");
            return;
        }

        let spacing = ui.spacing().item_spacing.y;
        let height =
            (ui.available_height() - spacing * (graphs.len() as f32 - 1.0)) / graphs.len() as f32;
        let window = self.history.window().as_secs_f64();
        let latest = GRAPHS
            .iter()
            .flat_map(|(_, metrics)| metrics.iter())
            .filter_map(|&m| self.history.series(m).last().map(|p| p[0]))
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
                    let points = self.history.series(metric);
                    if !points.is_empty() {
                        plot_ui.line(Line::new(line_name(metric), PlotPoints::from(points)));
                    }
                }
            });
        }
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
}
