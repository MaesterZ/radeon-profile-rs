//! The Fan tab: automatic, fixed or curve control, and the fan profile editor.

use eframe::egui;
use egui_plot::{Line, MarkerShape, Plot, PlotBounds, PlotPoint, PlotPoints, Points, VLine};
use radeon_profile_core::fan::FanController;
use radeon_profile_core::settings::{ConfigPaths, DEFAULT_FAN_PROFILE, Settings};

use crate::curve_edit::{CurveDraft, MAX_PERCENT, MAX_TEMP_C};
use crate::model::{FanModeChoice, Model};

/// Pixels within which a click picks a point of the curve.
const PICK_RADIUS: f32 = 14.0;

/// Where the settings are read from and saved to.
pub struct Config {
    pub settings: Settings,
    pub read_from: Option<ConfigPaths>,
    pub write_to: Option<ConfigPaths>,
}

impl Config {
    pub fn save(&mut self) -> Result<(), String> {
        let (Some(from), Some(to)) = (&self.read_from, &self.write_to) else {
            return Err("no configuration directory (HOME is not set)".to_owned());
        };
        self.settings
            .save(from, to)
            .map_err(|err| err.to_string())?;
        // From now on, the files just written are the ones to keep.
        self.read_from = Some(to.clone());
        Ok(())
    }

    /// A controller for the selected profile and hysteresis.
    pub fn controller(&self) -> FanController {
        let (_, curve) = self.settings.current_fan_profile();
        FanController::new(curve.clone(), self.settings.temperature_hysteresis_c as f32)
    }
}

/// The editor of the selected fan profile. The editor always shows the selected profile.
pub struct FanTab {
    editing: String,
    draft: CurveDraft,
    dragging: Option<usize>,
    new_name: String,
    message: Option<String>,
}

impl FanTab {
    pub fn new(settings: &Settings) -> Self {
        let (name, curve) = settings.current_fan_profile();
        Self {
            editing: name.to_owned(),
            draft: CurveDraft::from_curve(curve),
            dragging: None,
            new_name: String::new(),
            message: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, model: &mut Model, config: &mut Config) {
        if !model.card.has_fan_control() {
            ui.label("This card has no fan control.");
            return;
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Mode:");
            let mut mode = model.fan.mode();
            ui.selectable_value(&mut mode, FanModeChoice::Auto, "Automatic");
            ui.selectable_value(&mut mode, FanModeChoice::Fixed, "Fixed speed");
            ui.selectable_value(&mut mode, FanModeChoice::Curve, "Curve");
            if mode != model.fan.mode() {
                model
                    .fan
                    .set_mode(mode, &model.card, &mut model.daemon, || config.controller());
                // The buttons above were drawn with the old mode.
                ui.ctx().request_repaint();
            }

            if let Some(r) = model.history.latest() {
                ui.separator();
                let mut now = Vec::new();
                if let Some(rpm) = r.fan_rpm {
                    now.push(format!("{rpm} RPM"));
                }
                if let Some(percent) = r.fan_percent {
                    now.push(format!("{percent:.0} %"));
                }
                if let Some(temp) = r.temp_edge_c {
                    now.push(format!("{temp:.0} °C"));
                }
                ui.label(format!("Now: {}", now.join(", ")));
            }
        });

        if model.fan.mode() == FanModeChoice::Fixed {
            ui.horizontal(|ui| {
                ui.label("Speed:");
                let mut percent = model.fan.fixed_percent();
                let slider = egui::Slider::new(&mut percent, 0..=100).suffix(" %");
                if ui.add(slider).changed() {
                    model.fan.set_fixed_percent(percent);
                }
            });
        }
        for message in [&model.fan.message, &self.message].into_iter().flatten() {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }

        ui.separator();
        self.profile_bar(ui, model, config);
        let temp = model.history.latest().and_then(|r| r.temp_edge_c);
        let height = (ui.available_height() - 60.0).max(160.0);
        let before = (self.draft.clone(), config.settings.fan_profile_name.clone());
        self.editor(ui, temp, height);
        self.edit_buttons(ui, model, config);
        if before != (self.draft.clone(), config.settings.fan_profile_name.clone()) {
            // Widgets above were drawn with the old state.
            ui.ctx().request_repaint();
        }
    }

    /// Choice of the selected profile and the hysteresis.
    fn profile_bar(&mut self, ui: &mut egui::Ui, model: &mut Model, config: &mut Config) {
        ui.horizontal(|ui| {
            ui.label("Profile:");
            let mut selected = config.settings.current_fan_profile().0.to_owned();
            egui::ComboBox::from_id_salt("fan profile")
                .selected_text(&selected)
                .show_ui(ui, |ui| {
                    for name in config.settings.fan_profiles.keys() {
                        ui.selectable_value(&mut selected, name.clone(), name);
                    }
                });
            if selected != config.settings.fan_profile_name {
                config.settings.fan_profile_name = selected.clone();
                self.load(&selected, config);
                self.persist(model, config);
            }

            ui.separator();
            ui.label("Hysteresis:");
            let hysteresis = egui::DragValue::new(&mut config.settings.temperature_hysteresis_c)
                .range(0..=20)
                .suffix(" °C");
            let response = ui.add(hysteresis).on_hover_text(
                "When the temperature falls, the speed only changes once it is this much lower",
            );
            if response.drag_stopped() || response.lost_focus() {
                self.persist(model, config);
            }
        });
    }

    fn load(&mut self, name: &str, config: &Config) {
        if let Some(curve) = config.settings.fan_profiles.get(name) {
            self.editing = name.to_owned();
            self.draft = CurveDraft::from_curve(curve);
            self.dragging = None;
        }
    }

    /// Saves the settings and applies them to the running curve.
    fn persist(&mut self, model: &mut Model, config: &mut Config) {
        self.message = config
            .save()
            .err()
            .map(|err| format!("Cannot save the settings: {err}"));
        model.fan.set_curve(config.controller());
    }

    fn editor(&mut self, ui: &mut egui::Ui, temp: Option<f32>, height: f32) {
        let points: Vec<[f64; 2]> = self
            .draft
            .points()
            .iter()
            .map(|p| [f64::from(p.temp_c), f64::from(p.percent)])
            .collect();
        let mut line = points.clone();
        if let (Some(first), Some(last)) = (points.first(), points.last()) {
            line.insert(0, [0.0, first[1]]);
            line.push([f64::from(MAX_TEMP_C), last[1]]);
        }

        let response = Plot::new("fan curve")
            .height(height)
            .allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_double_click_reset(false)
            .x_axis_label("Temperature (°C)")
            .y_axis_label("Fan speed (%)")
            .y_axis_min_width(60.0)
            .show(ui, |plot_ui| {
                plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                    [-2.0, -4.0],
                    [f64::from(MAX_TEMP_C) + 2.0, f64::from(MAX_PERCENT) + 4.0],
                ));
                plot_ui.line(Line::new(&self.editing, PlotPoints::from(line)).width(2.0));
                plot_ui.points(
                    Points::new("Steps", PlotPoints::from(points))
                        .shape(MarkerShape::Circle)
                        .filled(true)
                        .radius(5.0),
                );
                if let Some(temp) = temp {
                    plot_ui.vline(VLine::new("Now", f64::from(temp)).width(1.0));
                }
            });

        let transform = response.transform;
        let response = response.response;
        let picked = |draft: &CurveDraft, pos: egui::Pos2| {
            draft
                .nearest(|p| {
                    let screen = transform.position_from_point(&PlotPoint::new(
                        f64::from(p.temp_c),
                        f64::from(p.percent),
                    ));
                    screen.distance(pos)
                })
                .filter(|&(_, distance)| distance <= PICK_RADIUS)
                .map(|(index, _)| index)
        };

        if let Some(pos) = response.interact_pointer_pos() {
            let value = transform.value_from_position(pos);
            if response.drag_started() {
                // A drag starts once the pointer has moved a little: pick the point where the
                // button was pressed, not where the pointer is now.
                let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                self.dragging = picked(&self.draft, origin);
            }
            if response.dragged()
                && let Some(index) = self.dragging
            {
                self.draft.move_point(index, value.x, value.y);
            }
            if response.double_clicked() && picked(&self.draft, pos).is_none() {
                self.draft.add_point(value.x, value.y);
            }
            if response.secondary_clicked()
                && let Some(index) = picked(&self.draft, pos)
            {
                self.draft.remove_point(index);
            }
        }
        if response.drag_stopped() {
            self.dragging = None;
        }
    }

    fn edit_buttons(&mut self, ui: &mut egui::Ui, model: &mut Model, config: &mut Config) {
        let saved = config
            .settings
            .fan_profiles
            .get(&self.editing)
            .is_some_and(|curve| curve.points() == self.draft.points());
        ui.horizontal(|ui| {
            if ui.add_enabled(!saved, egui::Button::new("Save")).clicked()
                && let Some(curve) = self.draft.to_curve()
            {
                config
                    .settings
                    .fan_profiles
                    .insert(self.editing.clone(), curve);
                self.persist(model, config);
            }
            if ui
                .add_enabled(!saved, egui::Button::new("Revert"))
                .clicked()
            {
                let name = self.editing.clone();
                self.load(&name, config);
            }
            let can_delete = self.editing != DEFAULT_FAN_PROFILE;
            if ui
                .add_enabled(can_delete, egui::Button::new("Delete"))
                .on_disabled_hover_text("The default profile cannot be removed")
                .clicked()
            {
                config.settings.fan_profiles.remove(&self.editing);
                config.settings.fan_profile_name = DEFAULT_FAN_PROFILE.to_owned();
                let name = config.settings.current_fan_profile().0.to_owned();
                self.load(&name, config);
                self.persist(model, config);
            }

            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.new_name)
                    .hint_text("New profile name")
                    .desired_width(160.0),
            );
            let name = self.new_name.trim().to_owned();
            let valid = !name.is_empty() && !config.settings.fan_profiles.contains_key(&name);
            if ui
                .add_enabled(valid, egui::Button::new("Save as"))
                .clicked()
                && let Some(curve) = self.draft.to_curve()
            {
                config.settings.fan_profiles.insert(name.clone(), curve);
                config.settings.fan_profile_name = name.clone();
                self.editing = name;
                self.new_name.clear();
                self.persist(model, config);
            }
        });
        ui.weak("Drag a point to move it, double-click to add one, right-click to remove one.");
    }
}
