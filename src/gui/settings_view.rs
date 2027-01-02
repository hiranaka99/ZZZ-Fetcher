//! The settings page. Every change applies at once.
use super::Desktop;
use super::kit::{self, Tone};
use super::settings::Picker;
use super::theme::{BACKGROUND, CONTROL_HEIGHT, action, display, helper_text};
use super::view::{margin, page_heading};
use eframe::egui::{self, vec2};

/// Space between two settings of one section.
const FIELD_GAP: f32 = 18.0;
/// Space between a section's content and the rule beside it.
const SECTION_GAP: f32 = 26.0;
/// The page stops here however wide the window is.
const PAGE_WIDTH: f32 = 720.0;
/// File names need no more than this.
const FIELD_WIDTH: f32 = 440.0;

impl Desktop {
    pub(super) fn settings_view(&mut self, ui: &mut egui::Ui, compact: bool) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt("settings_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(margin(compact), 0))
                            .show(ui, |ui| {
                                ui.set_max_width(PAGE_WIDTH);
                                self.settings_heading(ui, compact);
                                self.settings_sections(ui);
                            });
                    });
            });
    }

    /// The page's name with Restore defaults, above whatever stops a capture
    /// or could not be saved.
    fn settings_heading(&mut self, ui: &mut egui::Ui, compact: bool) {
        ui.add_space(if compact { 4.0 } else { 16.0 });
        egui::Sides::new().height(56.0).show(
            ui,
            |ui| ui.label(display("Settings", page_heading(compact))),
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
        ui.label(helper_text(
            "The App and Updates settings and Save pull history are kept for the next launch.",
        ));
        // The recording's own problem is shown beside its field instead.
        if self.validation.in_settings
            && self.validation.blocking != self.validation.recording
            && let Some(problem) = &self.validation.blocking
        {
            ui.add_space(6.0);
            kit::notice(ui, Tone::Error, problem);
        }
        if let Some(notice) = &self.notice {
            ui.add_space(6.0);
            kit::notice(ui, Tone::Warning, notice);
        }
        ui.add_space(14.0);
    }

    fn settings_sections(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        section(ui, "App", |ui| {
            kit::switch_row(
                ui,
                &mut settings.start_on_launch,
                "Start capture when the app opens",
                "Open the app with the game at its login screen.",
            );
            ui.add_space(FIELD_GAP);
            kit::switch_row(
                ui,
                &mut settings.close_with_game,
                "Close ZZZ-Fetcher when the game closes",
                "Stops and saves the capture first.",
            );
        });

        section(ui, "Updates", |ui| {
            kit::switch_row(
                ui,
                &mut self.settings.check_for_updates,
                "Check for updates automatically",
                "Asks GitHub when the app opens, then once a day. Nothing is installed by itself.",
            );
            ui.add_space(FIELD_GAP);
            self.update_settings(ui);
        });

        let settings = &mut self.settings;

        section(ui, "Export", |ui| {
            kit::switch_row(
                ui,
                &mut settings.options.pull_history,
                "Save pull history",
                "Asks HoYoverse online for your pulls. Open Search History in the game during the capture.",
            )
            .on_hover_text(
                "Uses the temporary access key the game receives when you open Search History. The key goes only to HoYoverse and is never saved.",
            );
            ui.add_space(FIELD_GAP);
            let live_import = settings.options.live_import;
            ui.add_enabled_ui(!live_import, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 40.0;
                    seconds(
                        ui,
                        "Capture time limit",
                        &mut settings.options.timeout,
                        Some("No limit"),
                    );
                    seconds(
                        ui,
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
            let label = kit::label(ui, "Export source name");
            ui.add_sized(
                vec2(ui.available_width().min(FIELD_WIDTH), CONTROL_HEIGHT),
                kit::text_field(&mut settings.options.source),
            )
            .labelled_by(label);
        });

        section(ui, "Live Import", |ui| {
            number(
                ui,
                "Port",
                egui::DragValue::new(&mut settings.options.live_port).range(1..=u16::MAX),
            );
        });

        section(ui, "Troubleshooting", |ui| {
            ui.scope(|ui| {
                ui.set_max_width(FIELD_WIDTH);
                settings
                    .log
                    .edit_filename(ui, "Log file", Picker::Log, &self.cwd);
            });
            ui.add_space(FIELD_GAP);
            kit::switch_row(
                ui,
                &mut settings.record,
                "Save diagnostic recording",
                "Each capture gets its own numbered file; earlier ones are kept.",
            );
            if settings.record {
                ui.add_space(FIELD_GAP);
                ui.scope(|ui| {
                    ui.set_max_width(FIELD_WIDTH);
                    settings.recording.edit_filename(
                        ui,
                        "Recording file",
                        Picker::Recording,
                        &self.cwd,
                    );
                });
                if let Some(error) = &self.validation.recording {
                    ui.add_space(6.0);
                    kit::notice(ui, Tone::Error, error);
                }
            }
        });
    }
}

/// A part of the page under a rule, with its name above its settings.
fn section(ui: &mut egui::Ui, title: &str, fields: impl FnOnce(&mut egui::Ui)) {
    kit::rule(ui, ui.cursor().min.y);
    ui.add_space(SECTION_GAP);
    ui.heading(display(title, 28.0));
    ui.add_space(6.0);
    fields(ui);
    ui.add_space(SECTION_GAP);
}

/// A labelled number that the player drags or types.
fn number(ui: &mut egui::Ui, text: &str, value: egui::DragValue<'_>) -> egui::Response {
    ui.vertical(|ui| {
        let label = kit::label(ui, text);
        ui.add_sized(vec2(112.0, CONTROL_HEIGHT), value.speed(1.0))
            .labelled_by(label)
    })
    .inner
}

/// A labelled whole number of seconds, zero or more. `zero` replaces the
/// figure where none means something other than no time.
fn seconds(ui: &mut egui::Ui, text: &str, value: &mut u64, zero: Option<&'static str>) {
    let field = match zero {
        Some(zero) if *value == 0 => {
            egui::DragValue::new(value).custom_formatter(move |_, _| zero.to_owned())
        }
        _ => egui::DragValue::new(value).suffix(" s"),
    };
    let response = number(ui, text, field);
    if let Some(zero) = zero {
        response.on_hover_text(format!("0 means {}.", zero.to_lowercase()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::desktop;
    use crate::gui::{DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE, Page, theme};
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
            desktop.page = Page::Capture;
            let has = |shown: &[String], text: &str| shown.iter().any(|label| label == text);

            let capture = frame(&ctx, &mut desktop, size, Vec::new());
            assert!(has(&capture, "Start capture") && has(&capture, "Region"));
            assert!(!has(&capture, "Restore defaults"));

            desktop.page = Page::Settings;
            desktop.notice = Some("Cannot save settings".into());
            let settings = frame(&ctx, &mut desktop, size, Vec::new());
            for text in [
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
        desktop.page = Page::Settings;
        let size = DEFAULT_WINDOW_SIZE;
        frame(&ctx, &mut desktop, size, Vec::new());
        desktop.typing = true;
        frame(&ctx, &mut desktop, size, escape());
        assert_eq!(desktop.page, Page::Settings);
        assert!(!desktop.typing);
        frame(&ctx, &mut desktop, size, escape());
        assert_eq!(desktop.page, Page::Capture);
    }

    #[test]
    fn a_running_capture_always_shows_the_board() {
        let ctx = context();
        let mut desktop = desktop(false);
        desktop.page = Page::Settings;
        desktop.start_test_run(&ctx, CaptureSnapshot::default());
        let shown = frame(&ctx, &mut desktop, DEFAULT_WINDOW_SIZE, Vec::new());
        assert!(shown.iter().any(|label| label == "Stop capture"));
        assert!(!shown.iter().any(|label| label == "Restore defaults"));
        desktop.request_stop();
        desktop.poll_to_end(&ctx);
    }
}
