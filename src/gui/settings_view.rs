//! The settings view. It takes the whole window under the header until the
//! player goes back to the capture.
use super::Desktop;
use super::settings::Picker;
use super::theme::{ERROR, GROUND, RAIL, RULE, WARNING, action, helper_text, label_row};
use eframe::egui::{self, vec2};

/// Space above a field's label when another field's help text precedes it.
const GROUP_GAP: f32 = 8.0;
/// Space between unrelated fields of one section.
const FIELD_GAP: f32 = 12.0;
/// Space between a section's content and the hairline beside it.
const SECTION_GAP: f32 = 18.0;
/// The fields stop here however wide the window is.
const FIELDS_WIDTH: f32 = 560.0;

impl Desktop {
    /// Return to the capture on Escape, unless it only ended a text edit:
    /// egui has already taken the focus away by the time the key is seen, so
    /// the previous frame says whether the player was typing.
    fn escape_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_typing && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.settings_open = false;
        }
    }

    pub(super) fn settings_view(&mut self, ui: &mut egui::Ui, compact: bool) {
        self.escape_settings(ui.ctx());
        let side = if compact { 16 } else { 20 };
        egui::Panel::top("settings_bar")
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(RAIL)
                    .inner_margin(egui::Margin::symmetric(side, 11)),
            )
            .show(ui, |ui| self.settings_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(GROUND))
            .show(ui, |ui| {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt("settings_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(side, 0))
                            .show(ui, |ui| {
                                self.settings_sections(ui, if compact { 192.0 } else { 252.0 });
                            });
                    });
            });
        self.settings_typing = ui.ctx().text_edit_focused();
    }

    /// The way back, the title and Restore defaults, above whatever stops a
    /// capture or could not be saved. It stays in place while the rest scrolls.
    fn settings_bar(&mut self, ui: &mut egui::Ui) {
        egui::Sides::new().height(30.0).shrink_left().show(
            ui,
            |ui| {
                if ui
                    .button(action("Back to capture"))
                    .on_hover_text("Changes apply as you make them. Esc also goes back.")
                    .clicked()
                {
                    self.settings_open = false;
                }
                ui.add_space(4.0);
                ui.heading("Settings");
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(helper_text("Only App and pull history settings are kept."))
                        .truncate(),
                );
            },
            |ui| {
                if ui
                    .add_enabled(
                        self.settings.customized(),
                        egui::Button::new(action("Restore defaults")),
                    )
                    .on_hover_text("Resets everything here except where files are saved.")
                    .on_disabled_hover_text("Everything here is at its default.")
                    .clicked()
                {
                    self.settings.restore_defaults();
                }
            },
        );
        // The recording's own problem is shown beside its field instead.
        if self.validation.in_settings
            && self.validation.blocking != self.validation.recording
            && let Some(problem) = &self.validation.blocking
        {
            ui.add(egui::Label::new(helper_text(problem).color(ERROR)).wrap());
        }
        if let Some(notice) = &self.notice {
            ui.add(egui::Label::new(helper_text(notice).color(WARNING)).wrap());
        }
    }

    fn settings_sections(&mut self, ui: &mut egui::Ui, titles: f32) {
        let settings = &mut self.settings;
        section(ui, titles, "App", |ui| {
            ui.checkbox(
                &mut settings.start_on_launch,
                "Start capture when the app opens",
            )
            .on_hover_text("Open the app with the game at its login screen.");
            ui.checkbox(
                &mut settings.close_with_game,
                "Close ZZZ-Fetcher when the game closes",
            )
            .on_hover_text("Stops and saves the capture first.");
        });

        rule(ui);
        section(ui, titles, "Export", |ui| {
            let live_import = settings.options.live_import;
            ui.add_enabled_ui(!live_import, |ui| {
                ui.columns(2, |columns| {
                    seconds(
                        &mut columns[0],
                        "Capture time limit",
                        &mut settings.options.timeout,
                        Some("No limit"),
                    );
                    seconds(
                        &mut columns[1],
                        "Wait after inventory arrives",
                        &mut settings.options.grace,
                        None,
                    );
                });
            });
            if live_import {
                ui.label(helper_text("Not used with Live Import."));
            }
            ui.add_space(FIELD_GAP);
            let label = label_row(ui, "Export source name", |_| {});
            let size = vec2(ui.available_width(), 30.0);
            ui.add_sized(
                size,
                egui::TextEdit::singleline(&mut settings.options.source),
            )
            .labelled_by(label);
            ui.add_space(FIELD_GAP);
            ui.checkbox(&mut settings.options.pull_history, "Save pull history")
                .on_hover_text(
                    "Uses the temporary access key the game receives when you open Search History. The key goes only to HoYoverse and is never saved.",
                );
            ui.label(helper_text(
                "Asks HoYoverse online for your pulls. Open Search History in the game during the capture.",
            ));
        });

        rule(ui);
        section(ui, titles, "Live Import", |ui| {
            let label = label_row(ui, "Port", |_| {});
            number(
                ui,
                label,
                egui::DragValue::new(&mut settings.options.live_port).range(1..=u16::MAX),
            );
        });

        rule(ui);
        section(ui, titles, "Troubleshooting", |ui| {
            settings
                .log
                .edit_filename(ui, "Log file", Picker::Log, &self.cwd);
            ui.add_space(FIELD_GAP);
            ui.checkbox(&mut settings.record, "Save diagnostic recording")
                .on_hover_text("Each capture gets its own numbered file; earlier ones are kept.");
            if settings.record {
                ui.add_space(GROUP_GAP);
                settings.recording.edit_filename(
                    ui,
                    "Recording file",
                    Picker::Recording,
                    &self.cwd,
                );
                if let Some(error) = &self.validation.recording {
                    ui.label(helper_text(error).color(ERROR));
                }
            }
        });
    }
}

/// A title column of width `titles`, with the section's fields beside it.
fn section(ui: &mut egui::Ui, titles: f32, title: &str, fields: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(SECTION_GAP);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            vec2(titles, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(titles);
                ui.heading(title);
            },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.set_width(ui.available_width().min(FIELDS_WIDTH));
            fields(ui);
        });
    });
    ui.add_space(SECTION_GAP);
}

/// The hairline between two sections.
fn rule(ui: &egui::Ui) {
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().min.y,
        egui::Stroke::new(1.0, RULE),
    );
}

/// A number the player drags or types, wide enough to read as a field and
/// aligned like one.
fn number(ui: &mut egui::Ui, label: egui::Id, value: egui::DragValue<'_>) -> egui::Response {
    // The row keeps a column from stretching the field to its own width.
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(104.0, 30.0),
            egui::Layout::top_down_justified(egui::Align::Min),
            |ui| ui.add(value.speed(1.0)).labelled_by(label),
        )
        .inner
    })
    .inner
}

/// A labelled whole number of seconds, zero or more. `zero` replaces the
/// figure where none means something other than no time.
fn seconds(ui: &mut egui::Ui, text: &str, value: &mut u64, zero: Option<&'static str>) {
    let label = label_row(ui, text, |_| {});
    let field = match zero {
        Some(zero) if *value == 0 => {
            egui::DragValue::new(value).custom_formatter(move |_, _| zero.to_owned())
        }
        _ => egui::DragValue::new(value).suffix(" s"),
    };
    let response = number(ui, label, field);
    if let Some(zero) = zero {
        response.on_hover_text(format!("0 means {}.", zero.to_lowercase()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::desktop;
    use crate::gui::{DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE, theme};
    use crate::pipeline::CaptureSnapshot;

    /// Draw one frame and return every label and value it exposes.
    fn frame(
        ctx: &egui::Context,
        desktop: &mut Desktop,
        size: [f32; 2],
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| desktop.show(ui));
        let tree = output.platform_output.accesskit_update.take().unwrap();
        output.drop_without_applying_deltas();
        tree.nodes
            .iter()
            .flat_map(|(_, node)| [node.label(), node.value()])
            .flatten()
            .map(str::to_owned)
            .collect()
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx.enable_accesskit();
        ctx
    }

    fn escape() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn settings_replace_the_capture_view_at_both_sizes() {
        for size in [MIN_WINDOW_SIZE, DEFAULT_WINDOW_SIZE] {
            let ctx = context();
            let mut desktop = desktop(false);
            let has = |shown: &[String], text: &str| shown.iter().any(|label| label == text);

            let capture = frame(&ctx, &mut desktop, size, Vec::new());
            assert!(has(&capture, "Start capture") && has(&capture, "More settings"));
            assert!(!has(&capture, "Back to capture"));

            desktop.settings_open = true;
            desktop.notice = Some("Cannot save settings".into());
            let settings = frame(&ctx, &mut desktop, size, Vec::new());
            for text in [
                "Back to capture",
                "Restore defaults",
                "Start capture when the app opens",
                "Capture time limit",
                "Save pull history",
                "Log file",
                "Cannot save settings",
            ] {
                assert!(has(&settings, text), "missing {text} at {size:?}");
            }
            assert!(!has(&settings, "Start capture") && !has(&settings, "Region"));
        }
    }

    #[test]
    fn escape_leaves_a_text_field_before_it_leaves_settings() {
        let ctx = context();
        let mut desktop = desktop(false);
        desktop.settings_open = true;
        let size = DEFAULT_WINDOW_SIZE;
        frame(&ctx, &mut desktop, size, Vec::new());
        desktop.settings_typing = true;
        frame(&ctx, &mut desktop, size, escape());
        assert!(desktop.settings_open);
        assert!(!desktop.settings_typing);
        frame(&ctx, &mut desktop, size, escape());
        assert!(!desktop.settings_open);
    }

    #[test]
    fn a_running_capture_always_shows_the_board() {
        let ctx = context();
        let mut desktop = desktop(false);
        desktop.settings_open = true;
        desktop.start_test_run(&ctx, CaptureSnapshot::default());
        let shown = frame(&ctx, &mut desktop, DEFAULT_WINDOW_SIZE, Vec::new());
        assert!(shown.iter().any(|label| label == "Stop capture"));
        assert!(!shown.iter().any(|label| label == "Back to capture"));
        desktop.request_stop();
        desktop.poll_to_end(&ctx);
    }
}
