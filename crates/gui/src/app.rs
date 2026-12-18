//! The main window: card details, then the Monitor, Fan, Power, Events, Info and Launch tabs.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use radeon_profile_core::history::{Metric, Unit};
use radeon_profile_core::settings::LoadReport;
use radeon_profile_core::{Card, Info, Limits, PowerLevel, Readings, Sysfs};
use radeon_profile_protocol::Request;

use crate::events_tab::EventsTab;
use crate::fan_tab::{Config, FanTab};
use crate::info_tab::InfoTab;
use crate::launch_tab::LaunchTab;
use crate::model::{self, Model, Repaint, SharedModel};
use crate::power_tab::PowerTab;
use crate::tray::{Command, TrayIcon, TrayState};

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
    /// Commands of the tray menu.
    commands: Receiver<Command>,
    tray: Option<Arc<TrayIcon>>,
    /// The window is closing to the tray rather than quitting.
    to_tray: bool,
    /// The window is being hidden in the tray (tray click), whatever the close-to-tray setting.
    hide_requested: bool,
    /// Quit was chosen in the tray menu: the next close exits.
    quit_requested: bool,
    /// The last error of a tray command, shown in the status bar.
    message: Option<String>,
    /// Problems of the settings file, shown in a dialog until dismissed.
    load_report: Option<LoadReport>,
}

/// What to do after a tray command, while the window is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Wait,
    ShowWindow,
    Exit,
}

/// Opens the window and runs until the program quits: closing the window either quits, or, with
/// "close to tray", keeps the program running in the system tray until the window is opened
/// again from there. Monitoring, the fan and the events keep running while the window is closed.
pub fn run(card: Card, config: Config, load_report: LoadReport) -> anyhow::Result<()> {
    let interval = Duration::from_secs_f64(config.settings.update_interval_s);
    let clock_levels_interval = Duration::from_secs_f64(config.settings.clock_levels_interval_s);
    let (sender, commands) = mpsc::channel();
    let repaint = Repaint::default();
    let info = card.info();
    let limits = card.limits();
    let model = Model::new(card);

    let tray = TrayIcon::spawn(
        TrayState {
            fan_profile: config.settings.fan_profile_name.clone(),
            close_to_tray: config.settings.close_to_tray,
            start_minimized: config.settings.start_minimized,
            ..TrayState::default()
        },
        sender,
        repaint.clone(),
    )
    .map(Arc::new);
    {
        let tray = tray.clone();
        let repaint = repaint.clone();
        model::spawn_worker(model.clone(), interval, move |model| {
            repaint.request();
            if let Some(tray) = &tray {
                tray.update(|state| state.update_from(model));
            }
        });
    }

    let start_hidden =
        config.settings.start_minimized && tray.as_ref().is_some_and(|t| t.is_available());
    let app = Rc::new(RefCell::new(App {
        info,
        limits,
        model,
        tab: initial_tab(),
        fan: FanTab::new(&config.settings),
        config,
        power: PowerTab::default(),
        events: EventsTab::default(),
        info_tab: InfoTab::new(Sysfs::system(), clock_levels_interval),
        launch: LaunchTab::default(),
        commands,
        tray,
        to_tray: false,
        hide_requested: false,
        quit_requested: false,
        message: None,
        load_report: (!load_report.is_empty()).then_some(load_report),
    }));

    let mut show = !start_hidden;
    loop {
        if show {
            let use_x11 = {
                let mut app = app.borrow_mut();
                app.window_shown(true);
                app.tray.is_some()
            };
            open_window(app.clone(), &repaint, use_x11)?;
            repaint.set(None);
            let mut app = app.borrow_mut();
            app.window_shown(false);
            if !app.to_tray {
                break;
            }
            log::info!("window closed to the tray");
        }
        // The window is closed: wait for the tray menu.
        let command = app.borrow().commands.recv();
        let Ok(command) = command else {
            break;
        };
        match app.borrow_mut().handle_command(command, None) {
            Next::Wait => show = false,
            Next::ShowWindow => show = true,
            Next::Exit => break,
        }
    }
    Ok(())
}

/// Opens a window for `app` and runs until it is closed. eframe keeps its event loop between
/// calls, so the window can be opened again.
///
/// With a tray icon, the window goes through X11 (XWayland on a Wayland desktop): a window closed
/// to the tray must disappear at once, but eframe destroys a closed window only when its event
/// loop runs again (at the next opening), and a Wayland window cannot be hidden in the meantime.
/// On X11 it is hidden before being closed. The event loop is created at the first opening, so
/// this is decided once.
fn open_window(app: Rc<RefCell<App>>, repaint: &Repaint, use_x11: bool) -> anyhow::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Radeon Profile")
        .with_app_id("radeon-profile")
        .with_inner_size([1100.0, 760.0])
        .with_min_inner_size([640.0, 480.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!("../../../dist/radeon-profile.png")) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(err) => log::warn!("cannot load the window icon: {err}"),
    }
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    if use_x11 && std::env::var_os("DISPLAY").is_some() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11 as _;
            builder.with_x11();
        }));
    }
    let repaint = repaint.clone();
    eframe::run_native(
        "Radeon Profile",
        options,
        Box::new(move |cc| {
            repaint.set(Some(cc.egui_ctx.clone()));
            Ok(Box::new(Window(app)))
        }),
    )
    .map_err(|err| anyhow::anyhow!("cannot open the window: {err}"))
}

/// The window's view of the [`App`], which outlives it.
struct Window(Rc<RefCell<App>>);

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut *self.0.borrow_mut(), ui, frame);
    }
}

impl App {
    fn tray_available(&self) -> bool {
        self.tray.as_ref().is_some_and(|tray| tray.is_available())
    }

    fn update_tray(&self, change: impl FnOnce(&mut TrayState)) {
        if let Some(tray) = &self.tray {
            tray.update(change);
        }
    }

    fn window_shown(&mut self, open: bool) {
        if open {
            // Decided again at the next close.
            self.to_tray = false;
            self.hide_requested = false;
        }
        self.update_tray(|state| state.window_open = open);
    }

    /// Applies a command of the tray menu. `ctx` is the open window, `None` while it is closed.
    fn handle_command(&mut self, command: Command, ctx: Option<&egui::Context>) -> Next {
        log::debug!("tray: {command:?}");
        match command {
            Command::ToggleWindow => match ctx {
                Some(ctx) => self.hide_to_tray(ctx),
                None => return Next::ShowWindow,
            },
            Command::ShowWindow => match ctx {
                Some(ctx) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                None => return Next::ShowWindow,
            },
            Command::Fan(mode) => {
                let mut model = model::lock(&self.model);
                let model = &mut *model;
                let config = &self.config;
                model
                    .fan
                    .set_mode(mode, &model.card, &mut model.daemon, || config.controller());
                self.message = model.fan.message.clone();
            }
            Command::PowerLevel(level) => self.set_power_level(level),
            Command::CloseToTray(on) => {
                self.config.settings.close_to_tray = on;
                self.save_settings();
            }
            Command::StartMinimized(on) => {
                self.config.settings.start_minimized = on;
                self.save_settings();
            }
            Command::Quit => {
                if self.launch.has_running() {
                    // Ask in the window whether to stop them.
                    self.launch.ask_quit();
                    match ctx {
                        Some(ctx) => ctx.send_viewport_cmd(egui::ViewportCommand::Focus),
                        None => return Next::ShowWindow,
                    }
                } else {
                    self.quit_requested = true;
                    self.to_tray = false;
                    match ctx {
                        Some(ctx) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        None => return Next::Exit,
                    }
                }
            }
        }
        Next::Wait
    }

    fn set_power_level(&mut self, level: PowerLevel) {
        let mut model = model::lock(&self.model);
        let model = &mut *model;
        let request = Request::SetPowerLevel {
            card: model.card.name().to_owned(),
            level,
        };
        self.message = model
            .daemon
            .request(&request)
            .err()
            .map(|err| format!("Cannot set the power level: {err}"));
    }

    fn save_settings(&mut self) {
        let settings = &self.config.settings;
        let (close_to_tray, start_minimized) = (settings.close_to_tray, settings.start_minimized);
        self.update_tray(|state| {
            state.close_to_tray = close_to_tray;
            state.start_minimized = start_minimized;
        });
        self.message = self
            .config
            .save()
            .err()
            .map(|err| format!("Cannot save the settings: {err}"));
    }

    /// Closes the window, keeping the program in the tray. The decision is taken here: a close
    /// asked by the program itself does not always come back as a close request.
    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        if !self.tray_available() {
            log::warn!("no system tray to hide the window in");
            return;
        }
        self.hide_requested = true;
        self.to_tray = true;
        // Hide first: the window is only destroyed when eframe runs again (next opening).
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Decides what closing the window (its close button) does: hide it in the tray, or quit
    /// (after asking about running programs).
    ///
    /// Minimizing to the tray (`minimizeToTray`) is not done: eframe does not report that a window
    /// was minimized, as it stops drawing it.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.hide_requested {
            return;
        }
        let quitting = self.quit_requested || self.launch.quit_confirmed();
        self.to_tray = !quitting && self.tray_available() && self.config.settings.close_to_tray;
        if !self.to_tray {
            self.launch.handle_close(ctx);
        }
    }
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
        while let Ok(command) = self.commands.try_recv() {
            self.handle_command(command, Some(ui.ctx()));
        }
        self.settings_problems(ui.ctx());
        let fan_profile = &self.config.settings.fan_profile_name;
        if let Some(tray) = &self.tray {
            tray.update(|state| {
                if state.fan_profile != *fan_profile {
                    state.fan_profile = fan_profile.clone();
                }
            });
        }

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
        egui::Panel::bottom("status").show(ui, |ui| status(ui, model, self.message.as_deref()));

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
        drop(guard);
        self.handle_close(ui.ctx());
        self.launch.quit_question(ui.ctx());
    }
}

impl App {
    /// Tells what went wrong while loading the settings, until dismissed.
    fn settings_problems(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.load_report else {
            return;
        };
        let file = self.config.paths.as_ref().map_or_else(
            || "The settings file".to_owned(),
            |paths| paths.file.display().to_string(),
        );
        let mut dismissed = false;
        let modal = egui::Modal::new(egui::Id::unique("settings problems")).show(ctx, |ui| {
            // Not `set_max_width`: with it, egui 0.38 does not draw the modal at all.
            ui.set_width(560.0);
            match &report.error {
                Some(error) => {
                    ui.heading("Settings could not be loaded");
                    ui.label(format!("{file} could not be read:"));
                    // Monospace, so that the marker of a TOML parse error lines up.
                    ui.label(
                        egui::RichText::new(error)
                            .monospace()
                            .color(ui.visuals().error_fg_color),
                    );
                    ui.label(
                        "The default settings are used. The file is kept as settings.toml.bak \
                         the next time a setting is saved.",
                    );
                }
                None => {
                    ui.heading("Some settings were ignored");
                    ui.label(format!(
                        "These values of {file} are not valid, so their defaults are used:"
                    ));
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for problem in &report.ignored {
                                ui.label(format!("• {problem}"));
                            }
                        });
                    ui.label("They are removed from the file the next time a setting is saved.");
                }
            }
            ui.add_space(4.0);
            if ui.button("OK").clicked() {
                dismissed = true;
            }
        });
        if dismissed || modal.should_close() {
            self.load_report = None;
        }
    }
}

fn status(ui: &mut egui::Ui, model: &Model, message: Option<&str>) {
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
        if let Some(message) = message {
            ui.separator();
            ui.colored_label(ui.visuals().error_fg_color, message);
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
