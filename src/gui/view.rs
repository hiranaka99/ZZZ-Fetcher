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
use crate::inventory::Section;
use crate::pipeline::{CaptureSnapshot, CaptureStage};
use crate::session::RunReport;
use chrono::Timelike as _;
use eframe::egui::{self, Color32, RichText, vec2};
use std::time::Duration;

/// The status line and the instruction under it, always chosen together.
struct Guidance {
    status: &'static str,
    color: Color32,
    next_step: &'static str,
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
        "Login and Session key arrive on the board as you enter the game.",
    ),
    (
        "Open Drive Discs, Agents and W-Engines",
        "Each screen delivers its section. When all three arrive, the export is saved for Zenless Optimizer → Settings → Upload.",
    ),
];

impl Desktop {
    fn guidance(&self) -> Guidance {
        let (status, color, next_step) = match &self.run {
            Run::Active(worker) if worker.stopping() => (
                "Stopping safely",
                TEXT,
                "Finishing capture cleanup. Inventory received so far will be saved.",
            ),
            Run::Active(_) => match self.progress.stage {
                CaptureStage::Starting => (
                    "Starting capture",
                    TEXT,
                    "Wait for capture to start before entering the game.",
                ),
                CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => (
                    "Ready for game login",
                    TEXT,
                    "Log into the game now, then open your inventory screens.",
                ),
                CaptureStage::RecoveringKey => (
                    "Reading game login",
                    TEXT,
                    "Keep the game open while the login is read.",
                ),
                CaptureStage::CollectingInventory => (
                    "Collecting inventory",
                    TEXT,
                    "Open Drive Discs, Agents and W-Engines. Capture stops when all three arrive.",
                ),
                CaptureStage::Complete => (
                    "Finishing export",
                    SUCCESS,
                    "All inventory sections received. Saving your export.",
                ),
            },
            Run::Failed(_) => (
                "Capture could not finish",
                ERROR,
                "Check the message below, then start a new capture from the game's login screen.",
            ),
            Run::Saved(report) => {
                // Amber beside the elapsed figure is the live colour, so a
                // caveat reads in words here; the notes under the board and
                // the affected row carry the warning mark.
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
            Run::Idle => {
                let (status, color) = if self.validation.blocking.is_some() {
                    ("Check capture settings", TEXT)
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
            Run::Active(worker) if worker.stopping() => waiting("Waiting"),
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
                (Stop::Section(section), CaptureStage::CollectingInventory) => (
                    Mark::Now,
                    "Waiting for you",
                    None,
                    Some(format!("Open {} in the game", section.plural())),
                ),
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
                for name in crate::session::regions() {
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
        seconds(ui, "Stop after", &mut settings.options.timeout);
        ui.label(helper_text(
            "Maximum capture time. Set 0 for no time limit.",
        ));
        ui.add_space(GROUP_GAP);
        seconds(
            ui,
            "Wait after inventory arrives",
            &mut settings.options.grace,
        );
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
                    ui.label(helper_text("Saved only when inventory is available."));
                });
                ui.add_space(18.0);
                ui.label(helper_text(
                    "Start at the game's login screen, then open Drive Discs, Agents and W-Engines.",
                ));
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
        if let Some(error) = opened {
            self.notice = Some(error);
        }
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

/// Anything about a saved export that the user should read before importing it.
fn has_notes(report: &RunReport) -> bool {
    report.skipped > 0 || report.cancelled() || report.failure().is_some()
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
        notes.push(format!(
            "Capture stopped early: {error}. The inventory received so far was saved."
        ));
    }
    if report.cancelled() {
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

    #[test]
    fn a_stage_is_reached_only_once_the_snapshot_says_so() {
        let mut progress = CaptureSnapshot {
            stage: CaptureStage::WaitingForLogin,
            sections: PerSection::default(),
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
}
