//! The Events tab: the list of events and their editor (`tab_events.cpp` and
//! `dialogs/dialog_rpevent.cpp` of the C++ version).

use eframe::egui;
use radeon_profile_core::events::{Event, Events, FanAction, MAX_TEMPERATURE_C, Trigger};
use radeon_profile_core::{PowerLevel, PowerProfile};

use crate::fan_tab::Config;
use crate::model::Model;

const INFO: &str = "Each event has a condition. When it is fulfilled, the event starts: its \
power profile, power level and fan setting are applied. While an event is active, the other \
events are not checked.\n\nWhen the condition of the active event is no longer fulfilled, the \
event ends and the power profile, power level and fan are restored to their state before it \
started. A temperature event ends one degree below its threshold, so that it does not flap.";

#[derive(Default)]
pub struct EventsTab {
    selected: Option<String>,
    dialog: Option<Dialog>,
    confirm_remove: Option<String>,
    message: Option<String>,
}

/// What the editor offers, depending on the card.
struct Choices<'a> {
    power_profiles: &'a [PowerProfile],
    power_levels: bool,
    fan: bool,
    fan_profiles: Vec<String>,
}

impl EventsTab {
    pub fn ui(&mut self, ui: &mut egui::Ui, model: &mut Model, config: &mut Config) {
        let mut changed = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            changed |= ui
                .checkbox(&mut config.settings.events_tracking, "Check events")
                .on_hover_text("Check the conditions of the enabled events at every refresh")
                .changed();
            ui.label("ⓘ").on_hover_text(INFO);
        });

        let active = model.events.active().map(str::to_owned);
        if let Some(active) = &active {
            ui.horizontal(|ui| {
                ui.label("Active event:");
                ui.strong(active);
                if ui
                    .button("Revert")
                    .on_hover_text("End the event now and restore the state from before it")
                    .clicked()
                {
                    model
                        .events
                        .revert(&model.card, &mut model.fan, &mut model.daemon);
                    ui.ctx().request_repaint();
                }
            });
        }
        let profiles = model.card.power_profiles();
        for message in [&model.events.message, &self.message].into_iter().flatten() {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        ui.separator();

        changed |= self.list(ui, &mut config.settings.events, &profiles);
        changed |= self.buttons(ui, &mut config.settings.events, active.as_deref());

        if let Some(dialog) = &mut self.dialog {
            let choices = Choices {
                power_profiles: &profiles,
                power_levels: model
                    .history
                    .latest()
                    .is_some_and(|r| r.power_level.is_some()),
                fan: model.card.has_fan_control(),
                fan_profiles: config.settings.fan_profiles.keys().cloned().collect(),
            };
            match dialog.show(ui.ctx(), &choices, &config.settings.events) {
                DialogResult::Open => {}
                DialogResult::Cancel => self.dialog = None,
                DialogResult::Save(name) => {
                    if let Some(original) = &dialog.original {
                        config.settings.events.remove(original);
                    }
                    config
                        .settings
                        .events
                        .insert(name.clone(), dialog.event.clone());
                    self.selected = Some(name);
                    self.dialog = None;
                    changed = true;
                }
            }
        }

        if changed {
            self.message = config
                .save()
                .err()
                .map(|err| format!("Cannot save the settings: {err}"));
            model.events.sync(&config.settings);
            ui.ctx().request_repaint();
        }
    }

    /// The table of events. Returns whether an event was enabled or disabled.
    fn list(&mut self, ui: &mut egui::Ui, events: &mut Events, profiles: &[PowerProfile]) -> bool {
        if events.is_empty() {
            ui.label("No events yet.");
            return false;
        }
        let mut changed = false;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 60.0).max(120.0))
            .show(ui, |ui| {
                egui::Grid::new("events")
                    .striped(true)
                    .num_columns(4)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("Enabled");
                        ui.strong("Name");
                        ui.strong("Condition");
                        ui.strong("Changes");
                        ui.end_row();
                        for (name, event) in events.iter_mut() {
                            changed |= ui.checkbox(&mut event.enabled, "").changed();
                            let selected = self.selected.as_ref() == Some(name);
                            let response = ui.selectable_label(selected, name);
                            if response.clicked() {
                                self.selected = Some(name.clone());
                            }
                            if response.double_clicked() {
                                self.dialog = Some(Dialog::edit(name, event));
                            }
                            ui.label(condition_text(event));
                            ui.label(changes_text(event, profiles));
                            ui.end_row();
                        }
                    });
            });
        changed
    }

    /// Add, edit and remove. Returns whether an event was removed.
    fn buttons(&mut self, ui: &mut egui::Ui, events: &mut Events, active: Option<&str>) -> bool {
        // The selection may be gone (renamed or removed).
        self.selected = self.selected.take().filter(|s| events.contains_key(s));
        let selected = self.selected.clone();
        let mut removed = false;

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Add").clicked() {
                self.dialog = Some(Dialog::add());
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Edit"))
                .clicked()
                && let Some((name, event)) = selected.as_ref().and_then(|s| events.get_key_value(s))
            {
                self.dialog = Some(Dialog::edit(name, event));
            }
            let is_active = selected.is_some() && selected.as_deref() == active;
            if ui
                .add_enabled(
                    selected.is_some() && !is_active,
                    egui::Button::new("Remove"),
                )
                .on_disabled_hover_text("Select an event that is not active")
                .clicked()
            {
                self.confirm_remove = selected.clone();
            }

            if let Some(name) = self.confirm_remove.clone() {
                ui.separator();
                ui.label(format!("Remove the event {name:?}?"));
                if ui.button("Remove").clicked() {
                    events.remove(&name);
                    self.confirm_remove = None;
                    removed = true;
                }
                if ui.button("Keep").clicked() {
                    self.confirm_remove = None;
                }
            }
        });
        ui.weak("Double-click an event to edit it.");
        removed
    }
}

enum DialogResult {
    Open,
    Cancel,
    /// Save the event under this name.
    Save(String),
}

/// The event being added or edited.
struct Dialog {
    /// Name of the edited event, `None` when adding one.
    original: Option<String>,
    name: String,
    event: Event,
    error: Option<String>,
}

impl Dialog {
    fn add() -> Self {
        Self {
            original: None,
            name: String::new(),
            event: Event {
                temperature_c: 70,
                fan_percent: 50,
                ..Event::default()
            },
            error: None,
        }
    }

    fn edit(name: &str, event: &Event) -> Self {
        Self {
            original: Some(name.to_owned()),
            name: name.to_owned(),
            event: event.clone(),
            error: None,
        }
    }

    fn show(&mut self, ctx: &egui::Context, choices: &Choices, events: &Events) -> DialogResult {
        let mut result = DialogResult::Open;
        let modal = egui::Modal::new(egui::Id::unique("event dialog")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(if self.original.is_some() {
                "Edit event"
            } else {
                "New event"
            });
            ui.add_space(6.0);
            egui::Grid::new("event dialog grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(260.0));
                    ui.end_row();

                    ui.label("");
                    ui.checkbox(&mut self.event.enabled, "Enabled");
                    ui.end_row();

                    ui.label("Trigger");
                    ui.horizontal(|ui| {
                        let trigger = &mut self.event.trigger;
                        ui.selectable_value(trigger, Trigger::Temperature, "Temperature");
                        ui.selectable_value(trigger, Trigger::Binary, "Binary");
                    });
                    ui.end_row();

                    match self.event.trigger {
                        Trigger::Temperature => {
                            ui.label("Above");
                            ui.add(
                                egui::DragValue::new(&mut self.event.temperature_c)
                                    .range(0..=MAX_TEMPERATURE_C)
                                    .suffix(" °C"),
                            );
                        }
                        Trigger::Binary => {
                            ui.label("Binary");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.event.binary)
                                    .hint_text("name or full path, as for pidof")
                                    .desired_width(260.0),
                            )
                            .on_hover_text("The event is active while this binary runs");
                        }
                    }
                    ui.end_row();

                    self.changes(ui, choices);
                });

            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().warn_fg_color, error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    match validate(self.original.as_deref(), &self.name, &self.event, events) {
                        Ok(name) => result = DialogResult::Save(name),
                        Err(error) => self.error = Some(error),
                    }
                }
                if ui.button("Cancel").clicked() {
                    result = DialogResult::Cancel;
                }
            });
        });
        if modal.should_close() && matches!(result, DialogResult::Open) {
            result = DialogResult::Cancel;
        }
        result
    }

    /// The power profile, power level and fan rows of the editor.
    fn changes(&mut self, ui: &mut egui::Ui, choices: &Choices) {
        let event = &mut self.event;
        if !choices.power_profiles.is_empty() || event.power_profile.is_some() {
            ui.label("Power profile");
            let text = event.power_profile.map_or("No change".to_owned(), |index| {
                profile_name(index, choices.power_profiles)
            });
            egui::ComboBox::from_id_salt("event power profile")
                .selected_text(text)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut event.power_profile, None, "No change");
                    for p in choices.power_profiles.iter().filter(|p| !p.is_custom()) {
                        ui.selectable_value(&mut event.power_profile, Some(p.index), &p.name);
                    }
                });
            ui.end_row();
        }

        if choices.power_levels || event.power_level.is_some() {
            ui.label("Power level");
            egui::ComboBox::from_id_salt("event power level")
                .selected_text(event.power_level.map_or("No change", PowerLevel::as_str))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut event.power_level, None, "No change");
                    for level in PowerLevel::ALL {
                        ui.selectable_value(&mut event.power_level, Some(level), level.as_str());
                    }
                });
            ui.end_row();
        }

        if choices.fan || event.fan != FanAction::NoChange {
            ui.label("Fan");
            ui.horizontal(|ui| {
                let text = match event.fan {
                    FanAction::NoChange => "No change".to_owned(),
                    FanAction::Auto => "Automatic".to_owned(),
                    FanAction::Fixed => "Fixed speed".to_owned(),
                    FanAction::Profile => format!("Profile {}", event.fan_profile),
                };
                egui::ComboBox::from_id_salt("event fan")
                    .selected_text(text)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut event.fan, FanAction::NoChange, "No change");
                        ui.selectable_value(&mut event.fan, FanAction::Auto, "Automatic");
                        ui.selectable_value(&mut event.fan, FanAction::Fixed, "Fixed speed");
                        for name in &choices.fan_profiles {
                            let selected =
                                event.fan == FanAction::Profile && event.fan_profile == *name;
                            if ui
                                .selectable_label(selected, format!("Profile {name}"))
                                .clicked()
                            {
                                event.fan = FanAction::Profile;
                                event.fan_profile = name.clone();
                            }
                        }
                    });
                if event.fan == FanAction::Fixed {
                    ui.add(egui::Slider::new(&mut event.fan_percent, 0..=100).suffix(" %"));
                }
            });
            ui.end_row();
        }
    }
}

/// Checks the editor before saving, as the C++ dialog does, and also refuses a name already
/// used by another event (the C++ version replaced it, or kept both when renaming). Returns the
/// name to save the event under.
fn validate(
    original: Option<&str>,
    name: &str,
    event: &Event,
    events: &Events,
) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The event needs a name.".to_owned());
    }
    if Some(name) != original && events.contains_key(name) {
        return Err(format!("There is already an event named {name:?}."));
    }
    if event.trigger == Trigger::Binary && event.binary.trim().is_empty() {
        return Err("The trigger is a binary, so the binary cannot be empty.".to_owned());
    }
    if event.fan == FanAction::Profile && event.fan_profile.is_empty() {
        return Err("Choose a fan profile.".to_owned());
    }
    Ok(name.to_owned())
}

fn condition_text(event: &Event) -> String {
    match event.trigger {
        Trigger::Temperature => format!("Temperature above {} °C", event.temperature_c),
        Trigger::Binary => format!("{} runs", event.binary.trim()),
    }
}

fn changes_text(event: &Event, profiles: &[PowerProfile]) -> String {
    let mut changes = Vec::new();
    if let Some(index) = event.power_profile {
        changes.push(format!("profile {}", profile_name(index, profiles)));
    }
    if let Some(level) = event.power_level {
        changes.push(format!("power level {level}"));
    }
    match event.fan {
        FanAction::NoChange => {}
        FanAction::Auto => changes.push("fan automatic".to_owned()),
        FanAction::Fixed => changes.push(format!("fan {} %", event.fan_percent)),
        FanAction::Profile => changes.push(format!("fan profile {}", event.fan_profile)),
    }
    if changes.is_empty() {
        "nothing".to_owned()
    } else {
        changes.join(", ")
    }
}

fn profile_name(index: u32, profiles: &[PowerProfile]) -> String {
    profiles
        .iter()
        .find(|p| p.index == index)
        .map_or_else(|| format!("#{index}"), |p| p.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles() -> Vec<PowerProfile> {
        ["BOOTUP_DEFAULT", "3D_FULL_SCREEN"]
            .iter()
            .enumerate()
            .map(|(index, name)| PowerProfile {
                index: index as u32,
                name: (*name).to_owned(),
                active: index == 0,
            })
            .collect()
    }

    #[test]
    fn descriptions() {
        let event = Event {
            trigger: Trigger::Binary,
            binary: " game ".to_owned(),
            power_profile: Some(1),
            power_level: Some(PowerLevel::High),
            fan: FanAction::Fixed,
            fan_percent: 80,
            ..Event::default()
        };
        assert_eq!(condition_text(&event), "game runs");
        assert_eq!(
            changes_text(&event, &profiles()),
            "profile 3D_FULL_SCREEN, power level high, fan 80 %"
        );

        let event = Event {
            temperature_c: 75,
            power_profile: Some(7),
            fan: FanAction::Profile,
            fan_profile: "loud".to_owned(),
            ..Event::default()
        };
        assert_eq!(condition_text(&event), "Temperature above 75 °C");
        assert_eq!(
            changes_text(&event, &profiles()),
            "profile #7, fan profile loud"
        );
        assert_eq!(changes_text(&Event::default(), &[]), "nothing");
    }

    #[test]
    fn validation() {
        let events = Events::from([("hot".to_owned(), Event::default())]);
        let event = Event::default();
        assert_eq!(
            validate(None, " new ", &event, &events),
            Ok("new".to_owned())
        );
        assert!(validate(None, "  ", &event, &events).is_err());
        assert!(validate(None, "hot", &event, &events).is_err());
        // Editing an event under its own name, or renaming it.
        assert_eq!(
            validate(Some("hot"), "hot", &event, &events),
            Ok("hot".to_owned())
        );
        assert_eq!(
            validate(Some("hot"), "hotter", &event, &events),
            Ok("hotter".to_owned())
        );

        let binary = Event {
            trigger: Trigger::Binary,
            binary: " ".to_owned(),
            ..Event::default()
        };
        assert!(validate(None, "game", &binary, &events).is_err());
        let profile = Event {
            fan: FanAction::Profile,
            ..Event::default()
        };
        assert!(validate(None, "fan", &profile, &events).is_err());
    }
}
