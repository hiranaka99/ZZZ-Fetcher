//! What the window shows: the header, the setup rail, the board and the log,
//! all drawn from the current `Run`.
use super::board::{self, Figures, Mark, Metrics, Row, Stop};
use super::settings::Picker;
use super::theme::{
    self, AMBER, ERROR, LINE, MUTED, RULE, SUCCESS, TEXT, WARNING, board_font, body_text, caps,
    field_label, helper_text, label_font, title_font,
};
use super::{Desktop, Run};
use crate::export::{MAX_LEVEL, RarityCounts};
use crate::inventory::{LiveHealth, Section};
use crate::pipeline::{CaptureSnapshot, CaptureStage, LiveSnapshot};
use crate::run::RunReport;
use crate::update_notice::{self, RELEASES_URL};
use chrono::Timelike as _;
use eframe::egui::{self, Color32, RichText, vec2};
use std::borrow::Cow;
use std::time::Duration;

/// The status line and the instruction under it, always chosen together.
struct Guidance {
    status: &'static str,
    color: Color32,
    next_step: Cow<'static, str>,
}

/// Whether the capture has passed `stop`, judged from its latest snapshot.
/// The export is not part of a snapshot; only a finished run can save it.
pub(super) fn reached(progress: &CaptureSnapshot, stop: Stop) -> bool {
    use CaptureStage::{CollectingInventory, Complete, RecoveringKey};
    match stop {
        Stop::Login => matches!(
            progress.stage,
            RecoveringKey | CollectingInventory | Complete
        ),
        Stop::SessionKey => matches!(progress.stage, CollectingInventory | Complete),
        Stop::Section(section) => progress.sections[section].is_some(),
        Stop::Export => false,
    }
}

/// "S 412 · A 380 · B –": a rank nobody holds shows a dash, not a zero.
fn ranks(counts: RarityCounts) -> String {
    let rank = |letter: &str, count: usize| match count {
        0 => format!("{letter} –"),
        count => format!("{letter} {}", board::grouped(count)),
    };
    [
        rank("S", counts.s),
        rank("A", counts.a),
        rank("B", counts.b),
    ]
    .join("  ·  ")
}

/// Height kept for the log under the board: its controls, a few lines and
/// the footer.
const LOG_RESERVE: f32 = 150.0;
/// The same for a log with nothing in it yet.
const EMPTY_LOG_RESERVE: f32 = 130.0;

/// Space above a field's label when another field's help text precedes it.
const GROUP_GAP: f32 = 8.0;

/// The three things a first capture has to get right, in order.
const STEPS: [(&str, &str); 3] = [
    (
        "Wait at the game's login screen",
        "Capture has to be running before you log in. Already in the game? Return to the login screen first.",
    ),
    (
        "Start capture, then log in",
        "The game sends Drive Discs, Agents and W-Engines automatically during login without opening inventory screens.",
    ),
    (
        "Export JSON or stream with Live Import",
        "File mode saves a ZOD JSON once all three sections arrive. Turn on Live Import to keep Zenless Optimizer updated until Stop, then save a backup.",
    ),
];

impl Desktop {
    fn guidance(&self) -> Guidance {
        if let Run::Active(worker) = &self.run
            && !worker.stopping()
            && let Some(live) = &self.progress.live
            && let Some(items) = live.health.unknown_items()
        {
            return Guidance {
                status: "Live Import needs an app update",
                color: TEXT,
                next_step: update_notice::guidance(items).into(),
            };
        }
        let (status, color, next_step) = match &self.run {
            Run::Active(worker) if worker.stopping() => {
                if self.run_live_import {
                    let has_backup = self
                        .progress
                        .live
                        .as_ref()
                        .is_some_and(|live| live.has_backup_candidate);
                    (
                        "Stopping Live Import",
                        TEXT,
                        if has_backup {
                            "Closing WebSocket server and saving this capture session's validated ZOD backup."
                        } else {
                            "Closing WebSocket server and finishing cleanup. Any existing export file stays untouched."
                        },
                    )
                } else {
                    (
                        "Stopping safely",
                        TEXT,
                        "Finishing capture cleanup. Inventory received so far will be saved.",
                    )
                }
            }
            Run::Active(_) => match self.progress.live.as_ref() {
                Some(live) => match &live.health {
                    LiveHealth::WaitingForLogin => (
                        "Waiting for game login",
                        TEXT,
                        "Log into the game now. Initial inventory arrives during login without opening screens; closing the browser leaves capture running.",
                    ),
                    LiveHealth::RecoveringKey => (
                        "Reading game login",
                        TEXT,
                        "Keep the game open while the session key is recovered.",
                    ),
                    LiveHealth::CollectingInventory => (
                        "Collecting initial inventory",
                        TEXT,
                        "Receiving Drive Discs, Agents and W-Engines during login without opening screens.",
                    ),
                    LiveHealth::Live if live.active_origin.is_some() => (
                        "Optimizer connected",
                        SUCCESS,
                        "Check Settings → Live Import in Zenless Optimizer. Link your database once for automatic updates. Look for the Live status.",
                    ),
                    LiveHealth::Live => (
                        "Live Import ready",
                        SUCCESS,
                        "Validated inventory ready. Open Zenless Optimizer to sync, or choose Stop capture to save a ZOD backup.",
                    ),
                    LiveHealth::OutOfDate { .. } => (
                        "Live Import out of date",
                        TEXT,
                        "Log into the game again to collect a fresh snapshot and restore live sync.",
                    ),
                    LiveHealth::UnverifiableAccount => (
                        "Account could not be verified",
                        TEXT,
                        "Live Import cannot stream this login. Turn off Live Import and run a standard JSON export.",
                    ),
                },
                None if self.run_live_import => (
                    "Starting Live Import",
                    TEXT,
                    "Starting local WebSocket server and capture before entering the game.",
                ),
                None => match self.progress.stage {
                    CaptureStage::Starting => (
                        "Starting capture",
                        TEXT,
                        "Wait for capture to start before entering the game.",
                    ),
                    CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => (
                        "Ready for game login",
                        TEXT,
                        "Log into the game now; initial inventory arrives automatically during login.",
                    ),
                    CaptureStage::RecoveringKey => (
                        "Reading game login",
                        TEXT,
                        "Keep the game open while the login is read.",
                    ),
                    CaptureStage::CollectingInventory => (
                        "Collecting inventory",
                        TEXT,
                        "Receiving Drive Discs, Agents and W-Engines during login without opening screens. Capture stops when all three arrive.",
                    ),
                    CaptureStage::Complete => (
                        "Finishing export",
                        SUCCESS,
                        "All inventory sections received. Saving your export.",
                    ),
                },
            },
            Run::Failed(_) => {
                if self.run_live_import {
                    (
                        "Live Import backup not saved",
                        ERROR,
                        "Existing export file was left untouched. Check the message below, or turn off Live Import for a standard JSON export.",
                    )
                } else {
                    (
                        "Capture could not finish",
                        ERROR,
                        "Check the message below, then start a new capture from the game's login screen.",
                    )
                }
            }
            Run::Saved(report) => {
                // Amber beside the elapsed figure is the live colour, so a
                // caveat reads in words here; the notes under the board and
                // the affected row carry the warning mark.
                if report.live_import {
                    let (status, color) = if has_notes(report) {
                        ("Backup saved with notes", TEXT)
                    } else {
                        ("Live Import backup saved", SUCCESS)
                    };
                    (
                        status,
                        color,
                        "Saved the current capture session's last complete, validated ZOD backup. Import in Zenless Optimizer → Settings → Upload if needed.",
                    )
                } else {
                    let (status, color) = if !report.complete {
                        ("Partial export saved", TEXT)
                    } else if has_notes(report) {
                        ("Export saved with notes", TEXT)
                    } else {
                        ("Export saved", SUCCESS)
                    };
                    (
                        status,
                        color,
                        "Import the JSON in Zenless Optimizer → Settings → Upload.",
                    )
                }
            }
            Run::Idle => {
                let (status, color) = if self.validation.blocking.is_some() {
                    ("Check capture settings", TEXT)
                } else if self.settings.options.live_import {
                    ("Ready for Live Import", TEXT)
                } else {
                    ("Ready to capture", TEXT)
                };
                (
                    status,
                    color,
                    if self.settings.options.live_import {
                        "Leave the game at its login screen, choose Start capture, then open Zenless Optimizer."
                    } else {
                        "Leave the game at its login screen, then choose Start capture."
                    },
                )
            }
        };
        Guidance {
            status,
            color,
            next_step: next_step.into(),
        }
    }

    /// The board, one row per stage, as the current run stands.
    fn rows(&self) -> Vec<Row> {
        Stop::ALL.into_iter().map(|stop| self.row(stop)).collect()
    }

    fn row(&self, stop: Stop) -> Row {
        let reached = reached(&self.progress, stop);
        let received = match stop {
            Stop::Section(section) => self.progress.sections[section],
            _ => None,
        };
        let arrived = (Mark::Arrived, "Arrived", received, None);
        let waiting = |status| (Mark::Waiting, status, None, None);
        let (mark, status, count, detail) = match &self.run {
            Run::Idle => match stop {
                Stop::Login => (
                    Mark::Next,
                    "Next",
                    None,
                    Some("Wait at the game's login screen".to_owned()),
                ),
                _ => waiting("Upcoming"),
            },
            Run::Active(_) if reached => arrived,
            Run::Active(worker) if worker.stopping() => match stop {
                Stop::Export
                    if self.run_live_import
                        && self
                            .progress
                            .live
                            .as_ref()
                            .is_some_and(|live| live.has_backup_candidate) =>
                {
                    (Mark::Now, "Saving", None, None)
                }
                _ => waiting("Waiting"),
            },
            Run::Active(_) => match (stop, self.progress.stage) {
                (Stop::Login, CaptureStage::Starting) => (
                    Mark::Waiting,
                    "Starting",
                    None,
                    Some("Stay on the login screen".to_owned()),
                ),
                (Stop::Login, CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin) => (
                    Mark::Now,
                    "Waiting for you",
                    None,
                    Some("Log into the game".to_owned()),
                ),
                (Stop::SessionKey, CaptureStage::RecoveringKey) => (
                    Mark::Now,
                    "Reading",
                    None,
                    Some("Keep the game open".to_owned()),
                ),
                (Stop::Section(_), CaptureStage::CollectingInventory) => (
                    Mark::Now,
                    "Receiving",
                    None,
                    Some("Arrives automatically during login".to_owned()),
                ),
                (Stop::Export, CaptureStage::Complete) if self.run_live_import => {
                    if self
                        .progress
                        .live
                        .as_ref()
                        .is_some_and(|live| !live.has_backup_candidate)
                    {
                        (
                            Mark::Missing,
                            "Not available",
                            None,
                            Some("Requires a verified complete snapshot for ZOD backup".to_owned()),
                        )
                    } else {
                        (
                            Mark::Waiting,
                            "On Stop",
                            None,
                            Some("Saves validated ZOD backup when stopped".to_owned()),
                        )
                    }
                }
                (Stop::Export, CaptureStage::Complete) => (Mark::Now, "Saving", None, None),
                _ => waiting("Waiting"),
            },
            Run::Failed(_) => match stop {
                Stop::Export => (Mark::Failed, "Not saved", None, None),
                _ if reached => arrived,
                _ => waiting("Not received"),
            },
            Run::Saved(report) => match stop {
                Stop::Export => (
                    Mark::Arrived,
                    "Saved",
                    None,
                    report
                        .out
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                ),
                Stop::Section(_) if !reached => (
                    Mark::Missing,
                    "Not received",
                    None,
                    Some("Capture again from the login screen to collect it".to_owned()),
                ),
                Stop::Section(section) => (
                    Mark::Arrived,
                    "Arrived",
                    Some(report.exported[section]),
                    exported_detail(report, section),
                ),
                // An export exists, so the login was read and its key recovered.
                Stop::Login | Stop::SessionKey => (Mark::Arrived, "Arrived", None, None),
            },
        };
        Row {
            stop,
            mark,
            status,
            arrived_at: self.arrivals[stop.index()].map(|arrival| arrival.at),
            count,
            detail,
        }
    }

    pub(super) fn header(&self, ui: &mut egui::Ui) {
        let now = self.now();
        // The clock shows minutes; wake up when the next one starts.
        ui.ctx()
            .request_repaint_after(Duration::from_secs(u64::from(60 - now.second().min(59))));
        egui::Sides::new().height(30.0).shrink_left().show(
            ui,
            |ui| {
                let (strip, _) = ui.allocate_exact_size(vec2(6.0, 26.0), egui::Sense::hover());
                ui.painter().rect_filled(strip, 1.0, LINE);
                ui.add_space(4.0);
                ui.label(RichText::new(crate::APP_NAME).font(title_font(22.0)));
                ui.add_space(4.0);
                ui.add(egui::Label::new(helper_text(&self.version_label)).truncate())
                    .on_hover_text("Game version targeted by the bundled protocol assets; the installed client version is not detected.");
            },
            |ui| {
                board::figures_label(
                    ui,
                    &now.format("%H:%M").to_string(),
                    title_font(22.0),
                    AMBER,
                    "Local time",
                )
                .on_hover_text("Local time. Arrival times on the board use the same clock.");
            },
        );
    }

    fn region_field(&mut self, ui: &mut egui::Ui) {
        let label = theme::label_row(ui, "Region", |_| {});
        let region = &mut self.settings.options.region;
        egui::ComboBox::from_id_salt("region")
            .selected_text(region.as_deref().unwrap_or("Auto-detect"))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                ui.selectable_value(region, None, "Auto-detect");
                for name in crate::run::regions() {
                    ui.selectable_value(region, Some(name.into()), name);
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Auto-detect selects your region from the game login.");
    }

    fn capture_button(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let ready = self.validation.blocking.is_none() && !self.close_pending;
        let (label, enabled) = match &self.run {
            Run::Active(worker) if worker.stopping() => ("Stopping…", false),
            Run::Active(_) => ("Stop capture", true),
            Run::Idle => ("Start capture", ready),
            Run::Failed(_) | Run::Saved(_) => ("Start new capture", ready),
        };
        let busy = self.busy();
        let size = vec2(size.x.max(80.0), size.y);
        let button = egui::Button::new(
            RichText::new(label)
                .font(label_font(15.0))
                .extra_letter_spacing(0.3),
        )
        .min_size(size);
        let add = |ui: &mut egui::Ui| {
            ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
                .inner
        };
        // Blue marks the next step: starting a capture, or, once an export
        // is saved, opening its folder. Stopping is the neutral control.
        let response = if busy || matches!(self.run, Run::Saved(_)) {
            add(ui)
        } else {
            theme::primary(ui, add)
        };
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
            egui::Button::new(theme::action("More settings…")).min_size(vec2(116.0, 32.0)),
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
                    if ui.button(theme::action("Restore defaults")).clicked() {
                        self.settings.reset_advanced();
                    }
                    if ui.button(theme::action("Done")).clicked() {
                        ui.close();
                    }
                });
            });
        self.advanced_open = open;
    }

    fn advanced_settings(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        ui.checkbox(
            &mut settings.start_on_launch,
            "Start capture when the app opens",
        );
        ui.label(helper_text(
            "Open the app with the game at its login screen. Saved for future launches.",
        ));
        ui.add_space(GROUP_GAP);
        ui.checkbox(
            &mut settings.close_with_game,
            "Close ZZZ-Fetcher when the game closes",
        );
        ui.label(helper_text(
            "Once Zenless Zone Zero has run and exited, stop and save the capture, then close the app. Saved for future launches.",
        ));
        ui.add_space(12.0);
        let live_import = settings.options.live_import;
        if live_import {
            ui.label(helper_text(
                "File export limits apply only when Live Import is off; Live Import runs until Stop.",
            ));
            ui.add_space(GROUP_GAP);
        }
        ui.add_enabled_ui(!live_import, |ui| {
            seconds(ui, "Stop after", &mut settings.options.timeout);
            ui.label(helper_text(
                "Maximum capture time in file export mode. Set 0 for no time limit.",
            ));
            ui.add_space(GROUP_GAP);
            seconds(
                ui,
                "Wait after inventory arrives",
                &mut settings.options.grace,
            );
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let label_id = ui.label(field_label("Live Import port")).id;
            ui.add(
                egui::DragValue::new(&mut settings.options.live_port)
                    .range(1..=u16::MAX)
                    .speed(1.0),
            )
            .labelled_by(label_id);
        });
        ui.label(helper_text(
            "Local WebSocket port for Zenless Optimizer (default 23314).",
        ));
        ui.add_space(12.0);
        let label_id = ui.label(field_label("Extra Zenless Optimizer sites")).id;
        ui.add(
            egui::TextEdit::singleline(&mut settings.allowed_sites)
                .desired_width(ui.available_width())
                .hint_text("https://optimizer.example"),
        )
        .labelled_by(label_id);
        ui.label(helper_text(
            "Live Import always allows https://hiranaka99.github.io and localhost ports 4200 and 4300. Separate extra sites with commas to save them for future launches.",
        ));
        ui.add_space(12.0);
        ui.checkbox(&mut settings.record, "Save diagnostic recording");
        ui.label(helper_text("Only needed for troubleshooting."));
        if settings.record {
            ui.add_space(GROUP_GAP);
            settings
                .recording
                .edit_filename(ui, "Recording file", Picker::Recording, &self.cwd);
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
            ui.add_space(GROUP_GAP);
            seconds(
                ui,
                "Search around login time",
                &mut settings.options.brute_window,
            );
        });
        ui.collapsing("Log and export details", |ui| {
            settings
                .log
                .edit_filename(ui, "Log file", Picker::Log, &self.cwd);
            ui.add_space(GROUP_GAP);
            let label = ui.label(field_label("Export source name")).id;
            ui.add(
                egui::TextEdit::singleline(&mut settings.options.source)
                    .desired_width(ui.available_width()),
            )
            .labelled_by(label);
        });
    }

    fn recording_note(&mut self, ui: &mut egui::Ui) {
        if self.settings.record && !self.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.label(helper_text("Diagnostic recording is on."));
                if ui.link("Turn off").clicked() {
                    self.settings.record = false;
                }
            });
        }
    }

    /// Why a capture cannot start, beside the fields and the start action.
    fn blocking_problem(&mut self, ui: &mut egui::Ui) {
        if let Some(problem) = &self.validation.blocking {
            ui.horizontal_wrapped(|ui| {
                ui.label(helper_text(problem).color(ERROR));
                // Offered only when the fix is in that popup; an export
                // problem is fixed in the field right here.
                if self.validation.in_settings && ui.link("Review settings").clicked() {
                    self.advanced_open = true;
                }
            });
            ui.add_space(2.0);
        }
    }

    fn walkthrough_link(&mut self, ui: &mut egui::Ui) {
        if ui
            .link("How it works")
            .on_hover_text("Show the three steps of a capture.")
            .clicked()
        {
            self.walkthrough_open = true;
        }
    }

    /// The setup rail beside the board.
    pub(super) fn rail(&mut self, ui: &mut egui::Ui) {
        let editable = !self.busy() && !self.close_pending;
        egui::Panel::bottom("capture_actions")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                top: 12,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                self.blocking_problem(ui);
                self.capture_button(ui, vec2(ui.available_width(), 44.0));
                ui.add_space(2.0);
                self.settings_button(ui);
                self.recording_note(ui);
            });
        egui::ScrollArea::vertical()
            .id_salt("setup_scroll")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    self.region_field(ui);
                    ui.add_space(12.0);
                    self.settings
                        .out
                        .edit_filename(ui, "Export file", Picker::Export, &self.cwd);
                    ui.label(helper_text(if self.settings.options.live_import {
                        "One ZOD backup saved on Stop if valid."
                    } else {
                        "Saved only when inventory is available."
                    }));
                    ui.add_space(12.0);
                    ui.checkbox(&mut self.settings.options.live_import, "Live Import");
                    ui.label(helper_text(format!(
                        "Stream updates to Zenless Optimizer (ws://127.0.0.1:{}/ws) until Stop.",
                        self.settings.options.live_port
                    )));
                });
                ui.add_space(18.0);
                ui.label(helper_text(if self.settings.options.live_import {
                    "Start at the game's login screen. Initial inventory arrives during login, then updates stream until Stop."
                } else {
                    "Start at the game's login screen. Initial inventory arrives during login without opening inventory screens."
                }));
                self.walkthrough_link(ui);
            });
    }

    /// The same setup as a short strip above the board, for narrow windows.
    pub(super) fn strip(&mut self, ui: &mut egui::Ui) {
        let editable = !self.busy() && !self.close_pending;
        ui.add_enabled_ui(editable, |ui| {
            ui.columns(2, |columns| {
                self.region_field(&mut columns[0]);
                self.settings.out.edit_filename_inline(
                    &mut columns[1],
                    "Export file",
                    Picker::Export,
                    &self.cwd,
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.settings.options.live_import, "Live Import");
                ui.label(helper_text(
                    "Stream updates to Zenless Optimizer until Stop (inventory arrives during login).",
                ));
            });
        });
        self.blocking_problem(ui);
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            let beside = 116.0 + 96.0 + ui.spacing().item_spacing.x * 2.0;
            self.capture_button(ui, vec2(ui.available_width() - beside, 36.0));
            self.settings_button(ui);
            self.walkthrough_link(ui);
        });
        self.recording_note(ui);
    }

    /// The board plate above the log.
    pub(super) fn work_area(&mut self, ui: &mut egui::Ui, compact: bool) {
        let side = if compact { 16 } else { 20 };
        // In a very short window the board scrolls, so the log and its footer
        // always keep their place below it. An empty log needs less.
        let reserve = if self.log.is_empty() {
            EMPTY_LOG_RESERVE
        } else {
            LOG_RESERVE
        };
        let (top, bottom) = if compact { (10, 8) } else { (14, 12) };
        let limit = (ui.available_height() - reserve - f32::from(top + bottom)).max(96.0);
        egui::Panel::top("board_plate")
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::BOARD)
                    .inner_margin(egui::Margin {
                        left: side,
                        right: side,
                        top,
                        bottom,
                    }),
            )
            .show(ui, |ui| {
                // A solid bar: when the board has to scroll, that is visible.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt("board_scroll")
                    // A panel offers only its previous height; without this
                    // floor the board could never grow to its full size.
                    .min_scrolled_height(limit)
                    .max_height(limit)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if self.walkthrough_open && !self.busy() {
                            self.walkthrough(ui, compact);
                        } else {
                            self.board(ui, compact);
                        }
                    });
            });
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: side,
                right: side,
                top: 10,
                bottom: 12,
            })
            .show(ui, |ui| self.log_area(ui));
    }

    /// Where the run stands, what to do next, and every stage's own row.
    fn board(&mut self, ui: &mut egui::Ui, compact: bool) {
        let guidance = self.guidance();
        let mut opened = None;
        egui::Sides::new().height(28.0).shrink_left().show(
            ui,
            |ui| {
                ui.label(
                    RichText::new(guidance.status)
                        .font(label_font(if compact { 18.0 } else { 20.0 }))
                        .color(guidance.color),
                );
                if !matches!(self.run, Run::Idle) {
                    let seconds = self.elapsed.as_secs();
                    ui.add_space(4.0);
                    board::figures_label(
                        ui,
                        &format!("{}:{:02}", seconds / 60, seconds % 60),
                        label_font(if compact { 18.0 } else { 20.0 }),
                        AMBER,
                        "Capture time",
                    )
                    .on_hover_text("How long this capture ran.");
                }
            },
            |ui| match &self.run {
                Run::Saved(report) => {
                    if theme::primary(ui, |ui| ui.button(theme::action("Open export folder")))
                        .clicked()
                    {
                        opened = crate::platform::open_folder(&report.out).err();
                    }
                    if ui
                        .button(theme::action("Copy path"))
                        .on_hover_text(report.out.display().to_string())
                        .clicked()
                    {
                        ui.ctx().copy_text(report.out.display().to_string());
                    }
                }
                _ if self.run_number > 0 => {
                    ui.label(helper_text(format!("Capture {}", self.run_number)));
                }
                _ => {}
            },
        );
        // The sentence is the next thing to do while a capture runs and
        // once an export is waiting to be imported.
        let step = if self.busy() || matches!(self.run, Run::Saved(_)) {
            body_text(guidance.next_step)
        } else {
            helper_text(guidance.next_step)
        };
        ui.add(egui::Label::new(step).wrap());
        if let Run::Failed(error) = &self.run {
            ui.add(egui::Label::new(body_text(error).color(ERROR)).wrap());
        }
        if self.offers_update()
            && ui
                .link("Get the latest version")
                .on_hover_text(RELEASES_URL)
                .clicked()
        {
            opened = crate::platform::open_url(RELEASES_URL).err();
        }
        if let Some(error) = opened {
            self.notice = Some(error);
        }
        if let Some(notice) = &self.notice {
            ui.add(egui::Label::new(helper_text(notice).color(WARNING)).wrap());
        }
        ui.add_space(if compact { 4.0 } else { 8.0 });
        let lit: Vec<_> = self
            .arrivals
            .iter()
            .map(|arrival| arrival.and_then(|arrival| arrival.lit))
            .collect();
        let metrics = if compact {
            Metrics::COMPACT
        } else {
            Metrics::WIDE
        };
        ui.scope(|ui| board::show(ui, &self.rows(), metrics, &lit));
        if matches!(self.run, Run::Active(_))
            && let Some(live) = self.progress.live.as_ref()
        {
            let lines = live_status_lines(live, &self.run_sites);
            if !lines.is_empty() {
                ui.add_space(6.0);
            }
            for (mark, color, text) in lines {
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 18.0), egui::Sense::hover());
                    board::paint_mark(ui.painter(), rect.center(), 5.0, mark);
                    ui.add(egui::Label::new(helper_text(text).color(color)).wrap());
                });
            }
        }
        if let Run::Saved(report) = &self.run {
            let notes = saved_notes(report);
            if !notes.is_empty() {
                ui.add_space(6.0);
            }
            for note in notes {
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 18.0), egui::Sense::hover());
                    board::paint_mark(ui.painter(), rect.center(), 5.0, Mark::Missing);
                    ui.add(egui::Label::new(helper_text(note).color(WARNING)).wrap());
                });
            }
        }
    }

    /// Whether to link to the newest version. After a failed run, only when
    /// its message is about the unknown items: with a backup at hand, the run
    /// failed for another reason, such as a file that could not be written.
    fn offers_update(&self) -> bool {
        self.progress.live.as_ref().is_some_and(|live| {
            live.health.unknown_items().is_some()
                && match self.run {
                    Run::Active(_) => true,
                    Run::Failed(_) => !live.has_backup_candidate,
                    Run::Idle | Run::Saved(_) => false,
                }
        })
    }

    /// The first-run explanation, set in the board's own rows.
    fn walkthrough(&mut self, ui: &mut egui::Ui, compact: bool) {
        ui.label(
            RichText::new("How a capture works").font(label_font(if compact {
                18.0
            } else {
                20.0
            })),
        );
        ui.add(
            egui::Label::new(helper_text(
                "ZZZ-Fetcher reads your inventory from the game's own login, so the order matters.",
            ))
            .wrap(),
        );
        ui.add_space(if compact { 4.0 } else { 8.0 });
        let title_size = if compact { 16.0 } else { 19.0 };
        for (index, (title, text)) in STEPS.into_iter().enumerate() {
            let top = ui.cursor().min.y;
            ui.painter().hline(
                ui.max_rect().x_range(),
                top,
                egui::Stroke::new(1.0, theme::ROW_RULE),
            );
            ui.add_space(if compact { 5.0 } else { 8.0 });
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (cell, _) =
                    ui.allocate_exact_size(vec2(40.0, title_size + 6.0), egui::Sense::hover());
                Figures::new(
                    ui.painter(),
                    &(index + 1).to_string(),
                    board_font(title_size),
                    MUTED,
                )
                .paint(ui.painter(), cell.left(), cell.center().y);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).font(board_font(title_size)));
                    ui.add(egui::Label::new(helper_text(text)).wrap());
                });
            });
            ui.add_space(if compact { 4.0 } else { 7.0 });
        }
        ui.add_space(4.0);
        if ui
            .add_sized([96.0, 32.0], egui::Button::new(theme::action("Got it")))
            .on_hover_text("Reopen this any time from How it works.")
            .clicked()
        {
            self.dismiss_walkthrough();
        }
    }

    fn log_area(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("log_header")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                bottom: 8,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                egui::Sides::new().height(30.0).show(
                    ui,
                    |ui| {
                        ui.label(caps("Log"));
                    },
                    |ui| self.log.controls(ui),
                );
                ui.add_space(2.0);
                let rule = ui.cursor().min.y;
                ui.painter()
                    .hline(ui.max_rect().x_range(), rule, egui::Stroke::new(1.0, RULE));
            });
        egui::Panel::bottom("log_footer")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                top: 8,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                let rule = ui.max_rect().top() - 8.0;
                ui.painter()
                    .hline(ui.max_rect().x_range(), rule, egui::Stroke::new(1.0, RULE));
                ui.add_space(2.0);
                let path = self
                    .log_path
                    .clone()
                    .unwrap_or_else(|| self.settings.log.resolved(&self.cwd));
                let shown = path.display().to_string();
                ui.horizontal(|ui| {
                    if ui
                        .button(theme::action("Log folder"))
                        .on_hover_text(&shown)
                        .clicked()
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
            ui.add_space(6.0);
            ui.scope(|ui| {
                // Never drawn over the footer, however short the window.
                ui.set_clip_rect(ui.available_rect_before_wrap().intersect(ui.clip_rect()));
                ui.set_max_width(560.0);
                // A line is shown whole or not at all.
                let room = ui.available_height();
                if room >= 22.0 {
                    ui.label(
                        body_text(if self.busy() {
                            "Waiting for session output…"
                        } else {
                            "Your capture log will appear here."
                        })
                        .color(MUTED),
                    );
                }
                if room >= 50.0 {
                    ui.label(helper_text(
                        "Progress and warnings are also saved automatically to the log file.",
                    ));
                }
            });
        } else {
            self.log.show(ui);
        }
    }
}

/// Live Import connection, health, and recovery lines shown on the board while active.
fn live_status_lines(live: &LiveSnapshot, sites: &str) -> Vec<(Mark, Color32, String)> {
    let connection = if let Some(origin) = &live.active_origin {
        let text = if live.standby_clients > 0 {
            format!(
                "Live Import {} · Connected to {origin} ({} standby)",
                live.endpoint, live.standby_clients
            )
        } else {
            format!("Live Import {} · Connected to {origin}", live.endpoint)
        };
        (Mark::Arrived, TEXT, text)
    } else {
        (
            Mark::Next,
            MUTED,
            format!(
                "Live Import {} · Waiting for Zenless Optimizer ({sites})",
                live.endpoint
            ),
        )
    };
    let health = match &live.health {
        LiveHealth::Live => (
            Mark::Arrived,
            TEXT,
            format!(
                "Capture session {} ready (seq {}) · Closing browser leaves capture running · ZOD backup ready for Stop",
                live.capture_session, live.published_seq
            ),
        ),
        LiveHealth::OutOfDate { reason, detail, .. } => {
            let backup = if live.has_backup_candidate {
                " Earlier validated snapshot from this login will be saved on Stop."
            } else {
                ""
            };
            let text = if let Some(items) = live.health.unknown_items() {
                // The guidance above the board says what to do about them.
                format!("Out of date ({}): {items}.{backup}", reason.label())
            } else {
                format!(
                    "Out of date ({}): {detail}. Log into the game again to restore live sync.{backup}",
                    reason.label()
                )
            };
            (Mark::Missing, WARNING, text)
        }
        LiveHealth::UnverifiableAccount => (
            Mark::Missing,
            WARNING,
            "Unverifiable account — live sync and backup disabled for this login. Turn off Live Import and run a standard JSON export.".to_owned(),
        ),
        LiveHealth::WaitingForLogin | LiveHealth::RecoveringKey | LiveHealth::CollectingInventory => {
            let text = if live.capture_session > 0 {
                format!(
                    "Capture session {} · Closing browser leaves capture running; Stop saves one validated ZOD backup once ready.",
                    live.capture_session
                )
            } else {
                "Closing browser leaves capture running; Stop capture saves one validated ZOD backup once a complete login arrives.".to_owned()
            };
            (Mark::Waiting, MUTED, text)
        }
    };
    vec![connection, health]
}

/// Anything about a saved export that the user should read before importing it.
fn has_notes(report: &RunReport) -> bool {
    report.skipped > 0 || (!report.live_import && report.cancelled()) || report.failure().is_some()
}

/// What an exported section is made of, beside its count on the board.
fn exported_detail(report: &RunReport, section: Section) -> Option<String> {
    if report.exported[section] == 0 {
        return None;
    }
    match section {
        Section::Discs => Some(ranks(report.breakdown.discs)),
        Section::Wengines => report.breakdown.wengines.map(ranks),
        // The bundled game data has no agent rank; the level cap is exported.
        Section::Agents => Some(format!(
            "{} at Lv {MAX_LEVEL}",
            board::grouped(report.breakdown.agents_at_max_level)
        )),
    }
}

/// The caveats of a saved export, each as one sentence.
fn saved_notes(report: &RunReport) -> Vec<String> {
    let mut notes = Vec::new();
    if !report.complete {
        notes.push(
            "Some inventory sections were missing. A new login capture can collect the rest."
                .to_owned(),
        );
    }
    if let Some(error) = report.failure() {
        let saved_what = if report.live_import {
            "The last complete, validated inventory was saved."
        } else {
            "The inventory received so far was saved."
        };
        notes.push(format!("Capture stopped early: {error}. {saved_what}"));
    }
    if report.cancelled() && !report.live_import {
        notes.push("Capture stopped. The inventory received so far was saved.".to_owned());
    }
    if report.skipped > 0 {
        let items = if report.skipped == 1 {
            "item was"
        } else {
            "items were"
        };
        notes.push(format!(
            "{} {items} skipped. See the warnings in the log.",
            report.skipped
        ));
    }
    notes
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::PerSection;
    use crate::preferences::Preferences;

    #[test]
    fn a_stage_is_reached_only_once_the_snapshot_says_so() {
        let mut progress = CaptureSnapshot {
            stage: CaptureStage::WaitingForLogin,
            sections: PerSection::default(),
            live: None,
        };
        assert!(Stop::ALL.into_iter().all(|stop| !reached(&progress, stop)));
        progress.stage = CaptureStage::RecoveringKey;
        assert!(reached(&progress, Stop::Login));
        assert!(!reached(&progress, Stop::SessionKey));
        progress.stage = CaptureStage::CollectingInventory;
        progress.sections.agents = Some(0);
        assert!(reached(&progress, Stop::SessionKey));
        assert!(reached(&progress, Stop::Section(Section::Agents)));
        assert!(!reached(&progress, Stop::Section(Section::Discs)));
        progress.stage = CaptureStage::Complete;
        assert!(!reached(&progress, Stop::Export));
    }

    #[test]
    fn an_unheld_rank_shows_a_dash() {
        let counts = RarityCounts {
            s: 1412,
            a: 380,
            b: 0,
        };
        assert_eq!(ranks(counts), "S 1,412  ·  A 380  ·  B –");
    }

    #[test]
    fn live_import_guidance_status_lines_and_rows_cover_states_and_login_copy() {
        use crate::inventory::{LiveHealth, OutOfDateReason};
        use crate::pipeline::LiveSnapshot;
        use crate::run::CaptureEnd;

        assert!(
            STEPS
                .iter()
                .any(|(_, body)| body.contains("without opening inventory screens"))
        );

        let cwd = std::env::temp_dir();
        let opts = crate::run::Options {
            live_import: true,
            ..crate::run::Options::default()
        };
        let mut desktop = Desktop::new(opts, cwd, Preferences::default());
        desktop.run_live_import = true;
        assert!(
            desktop
                .guidance()
                .next_step
                .contains("open Zenless Optimizer")
        );

        // Waiting for login / browser
        let waiting = LiveSnapshot {
            endpoint: "ws://127.0.0.1:23314/ws".into(),
            health: LiveHealth::WaitingForLogin,
            active_origin: None,
            standby_clients: 0,
            capture_session: 0,
            published_seq: 0,
            has_backup_candidate: false,
        };
        let sites = live_import_contract::describe_origins(&["https://optimizer.example".into()]);
        let lines = live_status_lines(&waiting, &sites);
        assert!(lines[0].2.contains("ws://127.0.0.1:23314/ws"));
        assert!(lines[0].2.contains("localhost:4200"));
        assert!(lines[0].2.contains("https://hiranaka99.github.io"));
        assert!(lines[0].2.contains("https://optimizer.example"));
        assert!(
            lines[1]
                .2
                .contains("Closing browser leaves capture running")
        );

        // Live streaming with connected browser + standby
        let live = LiveSnapshot {
            endpoint: "ws://127.0.0.1:23314/ws".into(),
            health: LiveHealth::Live,
            active_origin: Some("http://localhost:4300".into()),
            standby_clients: 2,
            capture_session: 1,
            published_seq: 3,
            has_backup_candidate: true,
        };
        let live_lines = live_status_lines(&live, &sites);
        assert!(live_lines[0].2.contains("http://localhost:4300"));
        assert!(live_lines[0].2.contains("2 standby"));
        assert!(live_lines[1].2.contains("seq 3"));

        // OutOfDate points to logging in again
        let stale = LiveSnapshot {
            health: LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                detail: "missed reads".into(),
                requires_new_login: true,
            },
            ..live.clone()
        };
        let stale_lines = live_status_lines(&stale, &sites);
        assert_eq!(stale_lines[1].0, Mark::Missing);
        assert!(stale_lines[1].2.contains("Log into the game again"));

        // Unknown items point to an app update instead
        let outdated = LiveSnapshot {
            health: crate::testutil::unknown_agent_health(9999),
            ..live.clone()
        };
        let (mark, _, text) = &live_status_lines(&outdated, &sites)[1];
        assert_eq!(*mark, Mark::Missing);
        assert!(text.starts_with("Out of date (unknown game items): Agent 9999. "));
        assert!(text.contains("will be saved on Stop"));
        assert!(!text.contains("Log into the game again"));

        // Unverifiable points to JSON fallback
        let unverifiable = LiveSnapshot {
            health: LiveHealth::UnverifiableAccount,
            has_backup_candidate: false,
            ..live.clone()
        };
        let unv_lines = live_status_lines(&unverifiable, &sites);
        assert!(unv_lines[1].2.contains("standard JSON export"));

        // Clean Stop in Live Import mode is not flagged as a partial-capture caveat
        let report = RunReport {
            out: std::path::PathBuf::from("backup.json"),
            exported: PerSection {
                discs: 10,
                agents: 2,
                wengines: 3,
            },
            breakdown: Default::default(),
            skipped: 0,
            complete: true,
            live_import: true,
            end: CaptureEnd::Cancelled,
        };
        assert!(!has_notes(&report));
        assert!(saved_notes(&report).is_empty());

        // CollectingInventory row explains automatic delivery during login without opening screens,
        // and Export row waits on Stop during Live Import runs.
        let ctx = egui::Context::default();
        let worker = super::super::worker::Worker::spawn(&ctx, |job| {
            while !job.stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            super::super::worker::Completion {
                result: Err("stopped".into()),
                log_error: None,
            }
        })
        .unwrap();
        desktop.run = Run::Active(worker);
        desktop.progress = CaptureSnapshot {
            stage: CaptureStage::CollectingInventory,
            sections: PerSection::default(),
            live: Some(waiting),
        };
        let disc_row = desktop.row(Stop::Section(Section::Discs));
        assert_eq!(disc_row.status, "Receiving");
        assert_eq!(
            disc_row.detail.as_deref(),
            Some("Arrives automatically during login")
        );

        desktop.progress = CaptureSnapshot {
            stage: CaptureStage::Complete,
            sections: PerSection {
                discs: Some(1),
                agents: Some(1),
                wengines: Some(1),
            },
            live: Some(LiveSnapshot {
                health: LiveHealth::Live,
                has_backup_candidate: true,
                endpoint: "ws://127.0.0.1:23314/ws".into(),
                active_origin: None,
                standby_clients: 0,
                capture_session: 1,
                published_seq: 1,
            }),
        };
        let export_row = desktop.row(Stop::Export);
        assert_eq!(export_row.status, "On Stop");
        desktop.progress.live = Some(stale);
        assert_eq!(desktop.guidance().status, "Live Import out of date");
        assert!(desktop.guidance().next_step.starts_with("Log into"));
        assert!(!desktop.offers_update());
        desktop.progress.live = Some(outdated.clone());
        assert_eq!(desktop.guidance().status, "Live Import needs an app update");
        assert_eq!(
            desktop.guidance().next_step,
            "This version of ZZZ-Fetcher doesn't know Agent 9999 yet. Update ZZZ-Fetcher; logging in again won't help. If you already have the newest version, wait for the next one. Until then, turn off Live Import and run a standard JSON export, which skips unknown items."
        );
        assert!(desktop.offers_update());
        desktop.progress.live = Some(live);
        assert_eq!(desktop.guidance().status, "Optimizer connected");
        assert!(desktop.guidance().next_step.contains("Link your database"));
        desktop.request_stop();
        assert_eq!(desktop.row(Stop::Export).status, "Saving");
        assert_eq!(desktop.guidance().status, "Stopping Live Import");

        // After a failed run the link needs a message that explains it: a
        // backup that could not be written is not about unknown items.
        desktop.progress.live = Some(outdated.clone());
        desktop.run = Run::Failed("cannot save export".into());
        assert!(!desktop.offers_update());
        desktop.progress.live = Some(LiveSnapshot {
            has_backup_candidate: false,
            ..outdated
        });
        assert!(desktop.offers_update());
    }

    #[test]
    fn live_import_export_row_marks_not_available_when_backup_candidate_is_missing() {
        use crate::inventory::LiveHealth;
        use crate::pipeline::LiveSnapshot;

        let ctx = egui::Context::default();
        let opts = crate::run::Options {
            live_import: true,
            ..crate::run::Options::default()
        };
        let mut desktop = Desktop::new(opts, std::env::temp_dir(), Preferences::default());
        let worker = super::super::worker::Worker::spawn(&ctx, |job| {
            while !job.stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            super::super::worker::Completion {
                result: Err("stopped".into()),
                log_error: None,
            }
        })
        .unwrap();
        desktop.run_live_import = true;
        desktop.run = Run::Active(worker);
        desktop.progress = CaptureSnapshot {
            stage: CaptureStage::Complete,
            sections: PerSection {
                discs: Some(1),
                agents: Some(1),
                wengines: Some(1),
            },
            live: Some(LiveSnapshot {
                endpoint: "ws://127.0.0.1:23314/ws".into(),
                health: LiveHealth::UnverifiableAccount,
                active_origin: None,
                standby_clients: 0,
                capture_session: 1,
                published_seq: 0,
                has_backup_candidate: false,
            }),
        };

        let export_row = desktop.row(Stop::Export);
        assert_eq!(export_row.mark, Mark::Missing);
        assert_eq!(export_row.status, "Not available");
        assert_eq!(
            export_row.detail.as_deref(),
            Some("Requires a verified complete snapshot for ZOD backup")
        );

        desktop.request_stop();
        assert_eq!(desktop.row(Stop::Export).status, "Waiting");
    }
}
