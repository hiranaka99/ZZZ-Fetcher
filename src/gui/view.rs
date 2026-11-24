//! What the window shows: the setup column and the transcript, both drawn
//! from the current `Run`.
use super::settings::Picker;
use super::theme::{
    ACCENT, ERROR, FIELD, MUTED, SUCCESS, TEXT, WARNING, body_text, field_label, helper_text,
    semibold_font,
};
use super::{Desktop, Run};
use crate::pipeline::CaptureStage;
use crate::session::RunReport;
use eframe::egui::{self, Color32, RichText};

/// The status line and the instruction under it, always chosen together.
struct Guidance {
    status: &'static str,
    color: Color32,
    next_step: &'static str,
}

impl Desktop {
    fn guidance(&self) -> Guidance {
        let (status, color, next_step) = match &self.run {
            Run::Active(worker) if worker.stopping() => (
                "Stopping safely…",
                WARNING,
                "Finishing capture cleanup. Inventory received so far will be saved.",
            ),
            Run::Active(_) => match self.progress.stage {
                CaptureStage::Starting => (
                    "Starting capture…",
                    TEXT,
                    "Wait for capture to start before entering the game.",
                ),
                CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => (
                    "Ready for game login",
                    TEXT,
                    "Log into the game now, then open your inventory screens.",
                ),
                CaptureStage::RecoveringKey => (
                    "Reading game login…",
                    TEXT,
                    "Keep the game open while the login is read.",
                ),
                CaptureStage::CollectingInventory => (
                    "Collecting inventory…",
                    TEXT,
                    "Open Drive Discs, Agents and W-Engines. Capture stops when all three arrive.",
                ),
                CaptureStage::Complete => (
                    "Finishing export…",
                    SUCCESS,
                    "All inventory sections received. Saving your export…",
                ),
            },
            Run::Failed(_) => (
                "Capture could not finish",
                ERROR,
                "Check the message below, then start a new capture from the game's login screen.",
            ),
            Run::Saved(report) => {
                let (status, color) = if !report.complete {
                    ("Partial export saved", WARNING)
                } else if has_notes(report) {
                    ("Export saved with notes", WARNING)
                } else {
                    ("Export saved", SUCCESS)
                };
                (
                    status,
                    color,
                    "Import the JSON in Zenless Optimizer → Settings → Upload.",
                )
            }
            Run::Idle => {
                let (status, color) = if self.validation.blocking.is_some() {
                    ("Check capture settings", WARNING)
                } else {
                    ("Ready to capture", TEXT)
                };
                (
                    status,
                    color,
                    "Leave the game at its login screen, then choose Start capture.",
                )
            }
        };
        Guidance {
            status,
            color,
            next_step,
        }
    }

    fn region_field(&mut self, ui: &mut egui::Ui) {
        let label = ui.label(field_label("Region")).id;
        let region = &mut self.settings.options.region;
        egui::ComboBox::from_id_salt("region")
            .selected_text(region.as_deref().unwrap_or("Auto-detect"))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(region, None, "Auto-detect");
                for name in crate::session::regions() {
                    ui.selectable_value(region, Some(name.into()), name);
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Auto-detect selects your region from the game login.");
    }

    fn capture_button(&mut self, ui: &mut egui::Ui, width: f32) {
        let ready = self.validation.blocking.is_none() && !self.close_pending;
        let (label, enabled) = match &self.run {
            Run::Active(worker) if worker.stopping() => ("Stopping…", false),
            Run::Active(_) => ("Stop capture", true),
            Run::Idle => ("Start capture", ready),
            Run::Failed(_) | Run::Saved(_) => ("Start new capture", ready),
        };
        let busy = self.busy();
        let size = egui::vec2(width.max(80.0), 40.0);
        let button = egui::Button::new(RichText::new(label).font(semibold_font(14.0)).color(TEXT))
            .min_size(size)
            .fill(if busy { FIELD } else { ACCENT });
        let response = ui
            .add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
            .inner;
        if let Some(problem) = &self.validation.blocking {
            response.clone().on_disabled_hover_text(problem);
        }
        if response.clicked() {
            if busy {
                self.request_stop();
            } else {
                self.start(ui.ctx());
            }
        }
    }

    fn settings_button(&mut self, ui: &mut egui::Ui) {
        let editable = !self.busy() && !self.close_pending;
        let response = ui.add_enabled(
            editable,
            egui::Button::new("More settings…").min_size(egui::vec2(116.0, 32.0)),
        );
        if response.clicked() {
            self.advanced_open = !self.advanced_open;
        }
        let mut open = self.advanced_open;
        let window = ui.ctx().content_rect();
        egui::Popup::from_response(&response)
            .open_bool(&mut open)
            .width(360.0_f32.min(window.width() - 32.0))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.heading("Capture settings");
                ui.label(helper_text("The defaults work for normal captures."));
                ui.add_space(8.0);
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .max_height((window.height() * 0.42).max(140.0))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!self.busy(), |ui| self.advanced_settings(ui));
                    });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Restore defaults").clicked() {
                        self.settings.reset_advanced();
                    }
                    if ui.button("Done").clicked() {
                        ui.close();
                    }
                });
            });
        self.advanced_open = open;
    }

    fn advanced_settings(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        seconds(ui, "Stop after", &mut settings.options.timeout);
        ui.label(helper_text(
            "Maximum capture time. Set 0 for no time limit.",
        ));
        seconds(
            ui,
            "Wait after inventory arrives",
            &mut settings.options.grace,
        );
        ui.add_space(12.0);
        ui.checkbox(&mut settings.record, "Save diagnostic recording");
        ui.label(helper_text("Only needed for troubleshooting."));
        if settings.record {
            settings
                .recording
                .edit(ui, "Recording filename", Picker::Recording);
            ui.label(helper_text(
                "Previous recordings are kept. A new numbered filename is chosen automatically.",
            ));
            if let Some(error) = &self.validation.recording {
                ui.label(helper_text(error).color(ERROR));
            }
        }
        ui.add_space(12.0);
        ui.collapsing("Session key recovery", |ui| {
            let label = ui.label(field_label("Login time override (optional)")).id;
            ui.add(
                egui::TextEdit::singleline(&mut settings.anchor)
                    .desired_width(ui.available_width())
                    .hint_text("Use capture time"),
            )
            .labelled_by(label);
            ui.label(helper_text(
                "Unix seconds, RFC3339, or YYYY-MM-DD HH:MM:SS.",
            ));
            seconds(
                ui,
                "Search around login time",
                &mut settings.options.brute_window,
            );
        });
        ui.collapsing("Log and export details", |ui| {
            settings.log.edit(ui, "Log file", Picker::Log);
            let label = ui.label(field_label("Export source name")).id;
            ui.add(
                egui::TextEdit::singleline(&mut settings.options.source)
                    .desired_width(ui.available_width()),
            )
            .labelled_by(label);
        });
    }

    pub(super) fn setup(&mut self, ui: &mut egui::Ui, compact: bool) {
        let busy = self.busy();
        let editable = !busy && !self.close_pending;
        egui::Panel::bottom(if compact {
            "compact_capture_actions"
        } else {
            "capture_actions"
        })
        .resizable(false)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 12,
            bottom: 0,
        }))
        .show(ui, |ui| {
            if compact {
                ui.horizontal(|ui| {
                    self.capture_button(ui, (ui.available_width() - 128.0).max(80.0));
                    self.settings_button(ui);
                });
            } else {
                self.capture_button(ui, ui.available_width());
                ui.add_space(4.0);
                self.settings_button(ui);
                // The compact layout shows this in the transcript header instead.
                if let Some(problem) = &self.validation.blocking {
                    ui.label(helper_text(problem).color(ERROR));
                    if ui.link("Review settings").clicked() {
                        self.advanced_open = true;
                    }
                }
            }
            if self.settings.record && !busy {
                ui.horizontal_wrapped(|ui| {
                    ui.label(helper_text("Diagnostic recording is on."));
                    if ui.link("Turn off").clicked() {
                        self.settings.record = false;
                    }
                });
            }
        });
        let scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .min_scrolled_height(0.0);
        if compact {
            scroll.id_salt("compact_essentials").show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.columns(2, |columns| {
                        self.region_field(&mut columns[0]);
                        self.settings.out.edit_filename(
                            &mut columns[1],
                            "Export filename",
                            Picker::Export,
                        );
                    });
                });
            });
        } else {
            scroll.id_salt("setup_scroll").show(ui, |ui| {
                ui.heading("Capture");
                ui.add_space(10.0);
                ui.label(body_text("Start at the game's login screen."));
                ui.label(helper_text(
                    "Then log in and open Drive Discs, Agents and W-Engines.",
                ));
                ui.add_space(22.0);
                ui.add_enabled_ui(editable, |ui| {
                    self.region_field(ui);
                    ui.add_space(14.0);
                    self.settings.out.edit(ui, "Save export to", Picker::Export);
                    ui.label(helper_text("Saved only when inventory is available."));
                });
                ui.add_space(20.0);
                ui.collapsing("Already logged in?", |ui| {
                    ui.label(helper_text("Return to the game's login screen before starting a new capture. The login is needed to read inventory."));
                });
            });
        }
    }

    pub(super) fn transcript(&mut self, ui: &mut egui::Ui, compact: bool) {
        egui::Panel::top("transcript_header")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 0,
                bottom: 10,
            }))
            .show(ui, |ui| {
                self.status(ui, compact);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| self.log.controls(ui));
                ui.add_space(4.0);
                ui.separator();
            });
        egui::Panel::bottom("transcript_footer")
            .resizable(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 8,
                bottom: 0,
            }))
            .show(ui, |ui| {
                let path = self
                    .log_path
                    .clone()
                    .unwrap_or_else(|| self.settings.log.resolved(&self.cwd));
                let shown = path.display().to_string();
                ui.horizontal(|ui| {
                    if ui.button("Log folder").on_hover_text(&shown).clicked()
                        && let Err(error) = crate::platform::open_folder(&path)
                    {
                        self.notice = Some(error);
                    }
                    ui.add(egui::Label::new(helper_text(&shown)).truncate())
                        .on_hover_text(&shown);
                });
                if let Some(note) = self.log.overflow_note() {
                    ui.label(helper_text(note).color(WARNING));
                }
            });
        if self.log.is_empty() {
            ui.add_space(18.0);
            ui.scope(|ui| {
                ui.set_max_width(560.0);
                ui.label(
                    body_text(if self.busy() {
                        "Waiting for session output…"
                    } else {
                        "Your capture log will appear here."
                    })
                    .color(MUTED),
                );
                ui.label(helper_text(
                    "Progress and warnings are also saved automatically to the log file.",
                ));
            });
        } else {
            self.log.show(ui);
        }
    }

    /// Where the run stands, what to do next, and the result once there is one.
    fn status(&mut self, ui: &mut egui::Ui, compact: bool) {
        let guidance = self.guidance();
        ui.horizontal_wrapped(|ui| {
            ui.heading("Live output");
            ui.label(field_label(guidance.status).color(guidance.color));
            if !matches!(self.run, Run::Idle) {
                let secs = self.elapsed.as_secs();
                ui.label(helper_text(format!("{}:{:02}", secs / 60, secs % 60)));
            }
        });
        ui.label(helper_text(guidance.next_step));
        match &self.run {
            Run::Active(_) if self.progress.stage != CaptureStage::Starting => {
                ui.horizontal_wrapped(|ui| {
                    for (section, count) in self.progress.sections.iter() {
                        let (value, color) = match count {
                            Some(count) => (count.to_string(), SUCCESS),
                            None => ("waiting".into(), MUTED),
                        };
                        ui.label(
                            field_label(format!("{}: {value}", section.plural())).color(color),
                        );
                        ui.add_space(8.0);
                    }
                });
            }
            Run::Failed(error) => {
                ui.add(egui::Label::new(body_text(error).color(ERROR)).wrap());
            }
            Run::Active(_) | Run::Saved(_) | Run::Idle => {}
        }
        if let Some(notice) = &self.notice {
            ui.add(egui::Label::new(helper_text(notice).color(WARNING)).wrap());
        }
        // The wide layout shows this under the capture button instead.
        if compact && let Some(problem) = &self.validation.blocking {
            ui.label(helper_text(problem).color(ERROR));
        }
        if let Run::Saved(report) = &self.run
            && let Some(error) = saved_summary(ui, report)
        {
            self.notice = Some(error);
        }
    }
}

/// Anything about a saved export that the user should read before importing it.
fn has_notes(report: &RunReport) -> bool {
    report.skipped > 0 || report.cancelled() || report.failure().is_some()
}

/// What was exported, its caveats, and a way to reach the file. Returns the
/// error if opening the folder failed.
fn saved_summary(ui: &mut egui::Ui, report: &RunReport) -> Option<String> {
    let note = |ui: &mut egui::Ui, text: String| {
        ui.label(helper_text(text).color(WARNING));
    };
    ui.add_space(6.0);
    let counts: Vec<_> = report
        .exported
        .iter()
        .map(|(section, &count)| format!("{count} {}", section.noun(count)))
        .collect();
    ui.label(field_label(counts.join("  ·  ")).font(semibold_font(14.0)));
    if !report.complete {
        note(
            ui,
            "Some inventory sections were missing. A new login capture can collect the rest."
                .into(),
        );
    }
    if let Some(error) = report.failure() {
        note(
            ui,
            format!("Capture stopped early: {error}. The inventory received so far was saved."),
        );
    }
    if report.cancelled() {
        note(
            ui,
            "Capture stopped. The inventory received so far was saved.".into(),
        );
    }
    if report.skipped > 0 {
        let items = if report.skipped == 1 {
            "item was"
        } else {
            "items were"
        };
        note(
            ui,
            format!(
                "{} {items} skipped. See the warnings in the log.",
                report.skipped
            ),
        );
    }
    ui.horizontal_wrapped(|ui| {
        let name = report.out.file_name().unwrap_or_default().to_string_lossy();
        ui.label(helper_text(format!("Saved: {name}")))
            .on_hover_text(report.out.display().to_string());
        ui.button("Open export folder")
            .clicked()
            .then(|| crate::platform::open_folder(&report.out).err())
            .flatten()
    })
    .inner
}

/// A labelled whole number of seconds, zero or more.
fn seconds<Num: egui::emath::Numeric>(ui: &mut egui::Ui, label: &str, value: &mut Num) {
    ui.horizontal(|ui| {
        let label_id = ui.label(field_label(label)).id;
        ui.add(
            egui::DragValue::new(value)
                .range(0.0..=Num::MAX.to_f64())
                .speed(1.0)
                .suffix(" s"),
        )
        .labelled_by(label_id);
    });
}
