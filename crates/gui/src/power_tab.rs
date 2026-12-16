//! The Power tab: power level, power profile and power cap.

use eframe::egui;
use radeon_profile_core::{Card, Limits, PowerLevel, Readings};
use radeon_profile_protocol::Request;

use crate::daemon::Daemon;

#[derive(Default)]
pub struct PowerTab {
    /// Power cap chosen with the slider, in watts; `None` until the first reading.
    cap_w: Option<f32>,
    message: Option<String>,
}

impl PowerTab {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        card: &Card,
        limits: &Limits,
        readings: Option<&Readings>,
        daemon: &mut Daemon,
    ) {
        let card_name = card.name().to_owned();
        let ctx = ui.ctx().clone();
        let mut send = |request: Request, message: &mut Option<String>| {
            *message = daemon.request(&request).err();
            // Show the new value without waiting for the next reading.
            ctx.request_repaint();
        };

        ui.add_space(4.0);
        egui::Grid::new("power")
            .num_columns(2)
            .spacing([16.0, 12.0])
            .show(ui, |ui| {
                if let Some(current) = readings.and_then(|r| r.power_level) {
                    ui.label("Power level");
                    let mut level = current;
                    egui::ComboBox::from_id_salt("power level")
                        .selected_text(level.as_str())
                        .show_ui(ui, |ui| {
                            for l in PowerLevel::ALL {
                                ui.selectable_value(&mut level, l, l.as_str());
                            }
                        })
                        .response
                        .on_hover_text("power_dpm_force_performance_level");
                    if level != current {
                        send(
                            Request::SetPowerLevel {
                                card: card_name.clone(),
                                level,
                            },
                            &mut self.message,
                        );
                    }
                    ui.end_row();
                }

                let profiles = card.power_profiles();
                if !profiles.is_empty() {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add(egui::Label::new("Power profile").extend());
                    });
                    ui.vertical(|ui| {
                        for p in &profiles {
                            let enabled = !p.is_custom();
                            let mut response =
                                ui.add_enabled(enabled, egui::RadioButton::new(p.active, &p.name));
                            // One tooltip kind per widget: egui gives both the same popup,
                            // and the enabled one keeps it closed on a disabled widget.
                            if let Some(text) = p.description() {
                                response = if enabled {
                                    response.on_hover_text(text)
                                } else {
                                    response.on_disabled_hover_text(text)
                                };
                            }
                            if response.clicked() && !p.active {
                                send(
                                    Request::SetPowerProfile {
                                        card: card_name.clone(),
                                        index: p.index,
                                    },
                                    &mut self.message,
                                );
                            }
                        }
                    });
                    ui.end_row();
                }

                if let (Some(min), Some(max), Some(current)) = (
                    limits.power_cap_min_w,
                    limits.power_cap_max_w,
                    readings.and_then(|r| r.power_cap_w),
                ) && card.has_power_cap()
                    && max > 0.0
                {
                    // A minimum of 0 W means "no lower limit"; 1 W is the lowest useful cap.
                    let min = min.max(1.0);
                    ui.label("Power cap");
                    ui.horizontal(|ui| {
                        let cap = self.cap_w.get_or_insert(current);
                        ui.add(
                            egui::Slider::new(cap, min..=max)
                                .suffix(" W")
                                .step_by(1.0)
                                .fixed_decimals(0),
                        );
                        let cap = *cap;
                        if ui
                            .add_enabled((cap - current).abs() >= 0.5, egui::Button::new("Apply"))
                            .clicked()
                        {
                            send(power_cap(&card_name, cap), &mut self.message);
                        }
                        if let Some(default) = limits.power_cap_default_w
                            && ui
                                .add_enabled(
                                    (default - current).abs() >= 0.5,
                                    egui::Button::new(format!("Default ({default:.0} W)")),
                                )
                                .clicked()
                        {
                            self.cap_w = Some(default);
                            send(power_cap(&card_name, default), &mut self.message);
                        }
                    });
                    ui.end_row();
                }
            });

        if let Some(message) = &self.message {
            ui.add_space(8.0);
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
    }
}

fn power_cap(card: &str, watts: f32) -> Request {
    Request::SetPowerCap {
        card: card.to_owned(),
        microwatts: (f64::from(watts) * 1_000_000.0).round() as u64,
    }
}
