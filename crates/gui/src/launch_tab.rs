//! The Launch tab (the "Exec" tab of the C++ version): profiles that start a program with a
//! set of environment variables, and the output of the programs started from them.

use std::time::Duration;

use eframe::egui;
use radeon_profile_core::launch::{self, KnownValues, KnownVariable, LaunchProfile};

use crate::fan_tab::Config;
use crate::launch_run::{self, Run};
use crate::model::SharedModel;

/// A question waiting for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Remove(usize),
    Run(usize),
    CloseRun(usize),
    Quit,
}

pub struct LaunchTab {
    selected: Option<usize>,
    editor: Option<Editor>,
    runs: Vec<Run>,
    shown_run: Option<usize>,
    known: Vec<KnownVariable>,
    message: Option<String>,
    confirm: Option<Confirm>,
    quit_confirmed: bool,
}

struct Editor {
    /// The profile being edited, or `None` for a new one.
    index: Option<usize>,
    draft: LaunchProfile,
    /// Index in the list of known variables.
    known: Option<usize>,
    /// Value typed for a known variable that takes any value.
    input: String,
    error: Option<String>,
}

impl Editor {
    fn new(index: Option<usize>, draft: LaunchProfile) -> Self {
        Self {
            index,
            draft,
            known: None,
            input: String::new(),
            error: None,
        }
    }
}

impl Default for LaunchTab {
    fn default() -> Self {
        Self {
            selected: None,
            editor: None,
            runs: Vec::new(),
            shown_run: None,
            known: launch::known_variables(),
            message: None,
            confirm: None,
            quit_confirmed: false,
        }
    }
}

impl LaunchTab {
    pub fn ui(&mut self, ui: &mut egui::Ui, model: &SharedModel, config: &mut Config) {
        if let Some(editor) = &mut self.editor {
            match edit(ui, editor, &self.known, &config.settings.launch_profiles) {
                EditResult::Editing => {}
                EditResult::Cancel => self.editor = None,
                EditResult::Save => {
                    if let Some(editor) = self.editor.take() {
                        self.save_profile(editor, config);
                    }
                }
            }
            return;
        }

        ui.add_space(4.0);
        self.toolbar(ui, model, config);
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        ui.separator();

        let list_height = if self.runs.is_empty() {
            ui.available_height()
        } else {
            (ui.available_height() * 0.4).max(120.0)
        };
        egui::ScrollArea::both()
            .id_salt("launch profiles")
            .max_height(list_height)
            .auto_shrink([false, true])
            .show(ui, |ui| self.profile_list(ui, config));

        if !self.runs.is_empty() {
            ui.separator();
            self.runs_ui(ui);
        }
        self.confirmation(ui.ctx(), model, config);
    }

    /// Asks before closing the window while programs started from here still run, and stops
    /// them when the answer is yes (the C++ version asked the same question).
    /// Whether a program started from this tab still runs.
    pub fn has_running(&self) -> bool {
        self.runs.iter().any(Run::is_running)
    }

    /// Asks whether to stop the running programs and exit (Quit in the tray menu).
    pub fn ask_quit(&mut self) {
        self.confirm = Some(Confirm::Quit);
    }

    /// The user chose "Stop and exit": the next close of the window exits.
    pub fn quit_confirmed(&self) -> bool {
        self.quit_confirmed
    }

    pub fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.quit_confirmed {
            return;
        }
        if self.runs.iter().any(Run::is_running) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::Quit);
        }
    }

    /// Draws the question asked when closing the window, whatever the current tab.
    pub fn quit_question(&mut self, ctx: &egui::Context) {
        if self.confirm != Some(Confirm::Quit) {
            return;
        }
        let running: Vec<&str> = self
            .runs
            .iter()
            .filter(|r| r.is_running())
            .map(|r| r.name.as_str())
            .collect();
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("launch quit")).show(ctx, |ui| {
            ui.heading("Quit");
            ui.label(format!(
                "{} still running. Stop and exit anyway?",
                running.join(", ")
            ));
            ui.horizontal(|ui| {
                if ui.button("Stop and exit").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                for run in &self.runs {
                    run.stop();
                }
                self.confirm = None;
                self.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, model: &SharedModel, config: &mut Config) {
        let selected = self
            .selected
            .filter(|&i| i < config.settings.launch_profiles.len());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add").clicked() {
                self.editor = Some(Editor::new(None, LaunchProfile::default()));
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Edit"))
                .clicked()
                && let Some(i) = selected
            {
                self.open_editor(i, config);
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Remove"))
                .clicked()
            {
                self.confirm = selected.map(Confirm::Remove);
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Run"))
                .clicked()
                && let Some(i) = selected
            {
                self.run(i, ui.ctx(), model, config);
            }
            ui.separator();
            let before = (
                config.settings.launch_with_system_env,
                config.settings.launch_double_click_edits,
            );
            ui.checkbox(
                &mut config.settings.launch_with_system_env,
                "Append system environment",
            )
            .on_hover_text(
                "Start programs with the environment of this window plus the variables of the \
                 profile. When off, they get only the variables of the profile.",
            );
            ui.label("Double-click:");
            egui::ComboBox::from_id_salt("launch double click")
                .selected_text(if config.settings.launch_double_click_edits {
                    "Edit"
                } else {
                    "Run"
                })
                .show_ui(ui, |ui| {
                    let edits = &mut config.settings.launch_double_click_edits;
                    ui.selectable_value(edits, false, "Run");
                    ui.selectable_value(edits, true, "Edit");
                });
            let after = (
                config.settings.launch_with_system_env,
                config.settings.launch_double_click_edits,
            );
            if before != after {
                self.persist(config);
            }
        });
    }

    fn profile_list(&mut self, ui: &mut egui::Ui, config: &Config) {
        let profiles = &config.settings.launch_profiles;
        if profiles.is_empty() {
            ui.label("No launch profiles. Add one to start a program with a set of environment variables.");
            return;
        }
        let mut double_clicked = None;
        egui::Grid::new("launch profile list")
            .striped(true)
            .num_columns(5)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                for title in ["Name", "Program", "Arguments", "Environment", "GPU log"] {
                    ui.strong(title);
                }
                ui.end_row();
                for (i, p) in profiles.iter().enumerate() {
                    let response = ui.selectable_label(self.selected == Some(i), &p.name);
                    if response.clicked() {
                        self.selected = Some(i);
                    }
                    if response.double_clicked() {
                        double_clicked = Some(i);
                    }
                    ui.monospace(&p.binary);
                    ui.monospace(&p.arguments);
                    ui.monospace(p.env_settings());
                    let mut log = p.log_file.clone();
                    if !log.is_empty() && p.log_file_append_date {
                        log.push_str("_<date>");
                    }
                    ui.monospace(log);
                    ui.end_row();
                }
            });
        if let Some(i) = double_clicked {
            self.selected = Some(i);
            if config.settings.launch_double_click_edits {
                self.open_editor(i, config);
            } else {
                self.confirm = Some(Confirm::Run(i));
            }
        }
    }

    fn open_editor(&mut self, index: usize, config: &Config) {
        if let Some(profile) = config.settings.launch_profiles.get(index) {
            self.editor = Some(Editor::new(Some(index), profile.clone()));
        }
    }

    fn save_profile(&mut self, editor: Editor, config: &mut Config) {
        let profiles = &mut config.settings.launch_profiles;
        let index = match editor.index.filter(|&i| i < profiles.len()) {
            Some(i) => {
                profiles[i] = editor.draft;
                i
            }
            None => {
                profiles.push(editor.draft);
                profiles.len() - 1
            }
        };
        self.selected = Some(index);
        self.persist(config);
    }

    fn persist(&mut self, config: &mut Config) {
        self.message = config
            .save()
            .err()
            .map(|err| format!("Cannot save the settings: {err}"));
    }

    fn run(&mut self, index: usize, ctx: &egui::Context, model: &SharedModel, config: &Config) {
        let Some(profile) = config.settings.launch_profiles.get(index) else {
            return;
        };
        let interval = Duration::from_secs_f64(config.settings.update_interval_s);
        match launch_run::start(
            profile,
            config.settings.launch_with_system_env,
            model.clone(),
            interval,
            ctx.clone(),
        ) {
            Ok(run) => {
                self.runs.push(run);
                self.shown_run = Some(self.runs.len() - 1);
                self.message = None;
            }
            Err(err) => self.message = Some(format!("Cannot run {}: {err}", profile.name)),
        }
    }

    /// The programs started from here, and the output of the selected one.
    fn runs_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Programs:");
            for (i, run) in self.runs.iter().enumerate() {
                let text = format!("{} ({})", run.name, run.status());
                if ui
                    .selectable_label(self.shown_run == Some(i), text)
                    .clicked()
                {
                    self.shown_run = Some(i);
                }
            }
        });
        let Some(index) = self.shown_run.filter(|&i| i < self.runs.len()) else {
            return;
        };
        let run = &self.runs[index];
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Started {}:", run.started));
            ui.monospace(&run.command_line);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Process state: {}", run.status()));
            if run.is_running() && ui.button("Stop").clicked() {
                run.stop();
            }
            if ui.button("Save output to file").clicked() {
                self.message = Some(match run.save_output() {
                    Ok(path) => format!("Output saved to {}", path.display()),
                    Err(err) => format!("Cannot save the output: {err}"),
                });
            }
            close = ui.button("Close").clicked();
        });
        if close {
            if run.is_running() {
                self.confirm = Some(Confirm::CloseRun(index));
            } else {
                self.close_run(index);
                return;
            }
        }
        if let Some(path) = &run.log_path {
            ui.label(format!("GPU log: {}", path.display()));
        }
        if let Some(err) = run.log_error() {
            ui.colored_label(ui.visuals().warn_fg_color, err);
        }
        egui::ScrollArea::both()
            .id_salt(("launch output", index))
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                run.with_output(|output, dropped| {
                    if dropped > 0 {
                        ui.weak(format!("({dropped} bytes of older output dropped)"));
                    }
                    let mut text = output;
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
    }

    fn close_run(&mut self, index: usize) {
        if index < self.runs.len() {
            let run = self.runs.remove(index);
            run.stop();
        }
        self.shown_run = if self.runs.is_empty() {
            None
        } else {
            Some(index.min(self.runs.len() - 1))
        };
    }

    /// The questions asked before removing a profile, running one with a double-click, or
    /// closing the output of a program that still runs.
    fn confirmation(&mut self, ctx: &egui::Context, model: &SharedModel, config: &mut Config) {
        let Some(confirm) = self.confirm else {
            return;
        };
        let name = |i: usize| {
            config
                .settings
                .launch_profiles
                .get(i)
                .map(|p| p.name.clone())
                .unwrap_or_default()
        };
        let (title, question, yes) = match confirm {
            Confirm::Remove(i) => ("Remove", format!("Remove {:?}?", name(i)), "Remove"),
            Confirm::Run(i) => ("Run", format!("Run {:?}?", name(i)), "Run"),
            Confirm::CloseRun(_) => (
                "Close",
                "The program is still running. Stop it and close its output?".to_owned(),
                "Stop and close",
            ),
            // Asked by `quit_question`, whatever the tab.
            Confirm::Quit => return,
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("launch confirm")).show(ctx, |ui| {
            ui.heading(title);
            ui.label(question);
            ui.horizontal(|ui| {
                if ui.button(yes).clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        let Some(answer) = answer else {
            return;
        };
        self.confirm = None;
        if !answer {
            return;
        }
        match confirm {
            Confirm::Remove(i) => {
                if i < config.settings.launch_profiles.len() {
                    config.settings.launch_profiles.remove(i);
                    self.selected = None;
                    self.persist(config);
                }
            }
            Confirm::Run(i) => self.run(i, ctx, model, config),
            Confirm::CloseRun(i) => self.close_run(i),
            Confirm::Quit => {}
        }
    }
}

enum EditResult {
    Editing,
    Save,
    Cancel,
}

/// The profile editor (the second page of the C++ tab).
fn edit(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    known: &[KnownVariable],
    profiles: &[LaunchProfile],
) -> EditResult {
    let mut result = EditResult::Editing;
    ui.add_space(4.0);
    ui.heading(if editor.index.is_some() {
        "Edit launch profile"
    } else {
        "New launch profile"
    });
    let draft = &mut editor.draft;
    egui::Grid::new("launch profile")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut draft.name);
            ui.end_row();
            ui.label("Program");
            ui.add(
                egui::TextEdit::singleline(&mut draft.binary)
                    .hint_text("/path/to/program, or a name found in PATH")
                    .desired_width(400.0),
            );
            ui.end_row();
            ui.label("Arguments");
            ui.add(
                egui::TextEdit::singleline(&mut draft.arguments)
                    .hint_text("use \"double quotes\" for arguments with spaces")
                    .desired_width(400.0),
            );
            ui.end_row();
            ui.label("GPU log file");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut draft.log_file)
                        .hint_text("none")
                        .desired_width(300.0),
                )
                .on_hover_text(
                    "While the program runs, the GPU clocks, voltage and temperature are \
                     written to this file at every refresh. A name without a directory goes \
                     to ~/.local/share/radeon-profile.",
                );
                ui.checkbox(&mut draft.log_file_append_date, "Append date and time");
            });
            ui.end_row();
        });

    ui.separator();
    ui.strong("Environment variables");
    let height = (ui.available_height() - 80.0).max(160.0);
    let known_before = editor.known;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(260.0);
            egui::ScrollArea::vertical()
                .id_salt("known variables")
                .max_height(height)
                .show(ui, |ui| known_list(ui, &mut editor.known, known));
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_max_height(height);
            if let Some(var) = editor.known.and_then(|i| known.get(i)) {
                known_values(ui, var, &mut editor.draft, &mut editor.input);
                ui.separator();
            }
            env_table(ui, &mut editor.draft);
        });
    });

    if editor.known != known_before {
        editor.input.clear();
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.label("Environment:");
        ui.monospace(editor.draft.env_settings());
    });
    if let Some(err) = &editor.error {
        ui.colored_label(ui.visuals().error_fg_color, err);
    }
    ui.horizontal(|ui| {
        if ui.button("OK").clicked() {
            match check(editor, profiles) {
                Ok(()) => result = EditResult::Save,
                Err(err) => editor.error = Some(err),
            }
        }
        if ui.button("Cancel").clicked() {
            result = EditResult::Cancel;
        }
    });
    result
}

/// Checks the draft before saving it, and finds the program when only its name is given.
fn check(editor: &mut Editor, profiles: &[LaunchProfile]) -> Result<(), String> {
    let draft = &mut editor.draft;
    draft.name = draft.name.trim().to_owned();
    draft
        .env
        .retain(|v| !(v.name.trim().is_empty() && v.value.is_empty()));
    for var in &mut draft.env {
        var.name = var.name.trim().to_owned();
    }
    draft.validate()?;
    let duplicate = profiles
        .iter()
        .enumerate()
        .any(|(i, p)| p.name == draft.name && Some(i) != editor.index);
    if duplicate {
        return Err(format!("a profile named {:?} already exists", draft.name));
    }
    let path = std::env::var_os("PATH");
    let binary = launch::resolve_binary(&draft.binary, path.as_deref())
        .ok_or_else(|| format!("program {:?} not found in PATH", draft.binary.trim()))?;
    draft.binary = binary.to_string_lossy().into_owned();
    Ok(())
}

/// The variables shipped with the C++ version, by group.
fn known_list(ui: &mut egui::Ui, selected: &mut Option<usize>, known: &[KnownVariable]) {
    let mut group = None;
    for (i, var) in known.iter().enumerate() {
        if group != Some(var.group.as_str()) {
            group = Some(var.group.as_str());
            ui.add_space(4.0);
            ui.weak(&var.group);
        }
        if ui
            .selectable_label(*selected == Some(i), &var.name)
            .clicked()
        {
            *selected = Some(i);
        }
    }
}

/// The values of a known variable: checkboxes for its choices, or a text field.
fn known_values(
    ui: &mut egui::Ui,
    var: &KnownVariable,
    draft: &mut LaunchProfile,
    input: &mut String,
) {
    ui.strong(&var.name);
    match &var.values {
        KnownValues::UserInput => {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(input)
                        .hint_text(draft.env_value(&var.name).unwrap_or("value")),
                );
                if ui
                    .add_enabled(!input.is_empty(), egui::Button::new("Set"))
                    .clicked()
                {
                    draft.set_env(&var.name, input);
                    input.clear();
                }
                if ui
                    .add_enabled(
                        draft.env_value(&var.name).is_some(),
                        egui::Button::new("Remove"),
                    )
                    .clicked()
                {
                    draft.remove_env(&var.name);
                }
            });
        }
        KnownValues::Choices(choices) => {
            let mut selected: Vec<String> = draft
                .selected_choices(&var.name)
                .into_iter()
                .map(str::to_owned)
                .collect();
            let mut changed = false;
            egui::ScrollArea::vertical()
                .id_salt("known values")
                .max_height(160.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for choice in choices {
                            let mut on = selected.contains(choice);
                            if ui.checkbox(&mut on, choice).changed() {
                                changed = true;
                                if on {
                                    selected.push(choice.clone());
                                } else {
                                    selected.retain(|c| c != choice);
                                }
                            }
                        }
                    });
                });
            if changed {
                let selected: Vec<&str> = selected.iter().map(String::as_str).collect();
                draft.set_choices(var, &selected);
            }
        }
    }
}

/// The variables of the profile, editable.
fn env_table(ui: &mut egui::Ui, draft: &mut LaunchProfile) {
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("profile variables")
        .show(ui, |ui| {
            egui::Grid::new("profile variables grid")
                .num_columns(3)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    for (i, var) in draft.env.iter_mut().enumerate() {
                        let valid = launch::is_valid_env_name(var.name.trim());
                        let mut name = egui::TextEdit::singleline(&mut var.name)
                            .hint_text("NAME")
                            .desired_width(200.0);
                        if !valid {
                            name = name.text_color(ui.visuals().error_fg_color);
                        }
                        ui.add(name);
                        ui.add(
                            egui::TextEdit::singleline(&mut var.value)
                                .hint_text("value")
                                .desired_width(260.0),
                        );
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
            if ui.button("Add variable").clicked() {
                draft.env.push(launch::EnvVar::default());
            }
        });
    if let Some(i) = remove {
        draft.env.remove(i);
    }
}
