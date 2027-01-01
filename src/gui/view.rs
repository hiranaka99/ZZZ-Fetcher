//! What the window shows: the menu, the capture with its setup, board and log,
//! and the guide, all drawn from the current `Run`.
use super::board::{self, Detail, Mark, Metrics, Row, Stop};
use super::kit::{self, Icon, Tone};
use super::settings::Picker;
use super::theme::{
    self, BACKGROUND, HEADING, MUTED, STRIP, WARNING, body_text, bold_font, display, display_font,
    helper_text, semibold_font,
};
use super::{Desktop, Page, Run};
use crate::export::{Breakdown, MAX_LEVEL, RarityCounts};
use crate::inventory::{LiveHealth, Section};
use crate::pipeline::{CaptureSnapshot, CaptureStage, LiveSnapshot};
use crate::pull_history::Status;
use crate::run::RunReport;
use crate::update_notice::{self, RELEASES_URL};
use eframe::egui::{self, RichText, vec2};
use std::borrow::Cow;
use std::time::Duration;

/// The status line and the instruction under it, always chosen together.
struct Guidance {
    status: &'static str,
    /// Empty when a message elsewhere says what is wrong: after a failure, or
    /// while the form blocks a capture.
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
        Stop::Pulls => matches!(progress.pull_history, Some(Status::Done { .. })),
        Stop::Export => false,
    }
}

/// The space at the sides of every page.
pub(super) fn margin(compact: bool) -> i8 {
    if compact { 16 } else { 32 }
}

/// The size of a page's name.
pub(super) fn page_heading(compact: bool) -> f32 {
    if compact { 38.0 } else { 46.0 }
}

/// Height kept for a log with lines in it, whatever the board needs.
const LOG_MIN_HEIGHT: f32 = 150.0;
/// The strip of a log with nothing in it yet.
const EMPTY_LOG_HEIGHT: f32 = 64.0;
/// The setup beside the board needs at least this much.
const SETUP_MIN_HEIGHT: f32 = 372.0;

/// A login normally brings the inventory within a second.
const INVENTORY_DELAY: Duration = Duration::from_secs(15);

/// The three things a first capture has to get right, in order.
const STEPS: [(&str, &str); 3] = [
    (
        "Wait at the game's login screen",
        "Already in the game? Return to the login screen first.",
    ),
    (
        "Start capture, then log in",
        "Your inventory arrives during login. You don't need to open any inventory screens.",
    ),
    (
        "Import into Zenless Companion",
        "Upload the saved JSON file. Or turn on Live Import to keep Zenless Companion updated until you stop.",
    ),
];

impl Desktop {
    fn has_backup_candidate(&self) -> bool {
        self.progress
            .live
            .as_ref()
            .is_some_and(|live| live.has_backup_candidate)
    }

    /// The game logged in, but sends no inventory. It does not when it
    /// reconnects by itself, such as after the PC slept or a VPN connected.
    fn inventory_delayed(&self) -> bool {
        self.awaiting_since
            .is_some_and(|since| self.elapsed.saturating_sub(since) >= INVENTORY_DELAY)
    }

    fn guidance(&self) -> Guidance {
        const DELAYED: (&str, &str) = (
            "No full inventory yet",
            "Return to the login screen and log into the game again.",
        );
        if let Run::Active(worker) = &self.run
            && !worker.stopping()
            && let Some(live) = &self.progress.live
            && let Some(items) = live.health.unknown_items()
        {
            return Guidance {
                status: "Live Import needs an app update",
                next_step: update_notice::guidance(items).into(),
            };
        }
        let (status, next_step) = match &self.run {
            Run::Active(worker) if worker.stopping() => {
                if self.run_live_import {
                    (
                        "Stopping Live Import",
                        if self.has_backup_candidate() {
                            "Saving your backup."
                        } else {
                            "No backup to save. Any existing export file stays untouched."
                        },
                    )
                } else {
                    ("Stopping safely", "Saving the inventory received so far.")
                }
            }
            Run::Active(_) => match self.progress.live.as_ref() {
                Some(live) => match &live.health {
                    LiveHealth::WaitingForLogin => {
                        ("Waiting for game login", "Log into the game now.")
                    }
                    LiveHealth::RecoveringKey | LiveHealth::CollectingInventory
                        if self.inventory_delayed() =>
                    {
                        DELAYED
                    }
                    LiveHealth::RecoveringKey => ("Reading game login", "Keep the game open."),
                    LiveHealth::CollectingInventory => (
                        "Collecting initial inventory",
                        "You don't need to open any inventory screens.",
                    ),
                    LiveHealth::Live if live.active_origin.is_some() => (
                        "Zenless Companion connected",
                        "Link your database once in Zenless Companion → Settings → Live Import, then check for the Live status there.",
                    ),
                    LiveHealth::Live if live.has_backup_candidate => (
                        "Live Import ready",
                        "Open Zenless Companion to sync, or stop the capture to save a backup.",
                    ),
                    LiveHealth::Live => (
                        "Live Import ready",
                        "Open Zenless Companion to sync. The inventory is empty, so there is nothing to back up.",
                    ),
                    LiveHealth::OutOfDate { .. } => (
                        "Live Import out of date",
                        "Log into the game again to resume syncing.",
                    ),
                    LiveHealth::UnverifiableAccount => (
                        "Account could not be verified",
                        "Turn off Live Import and run a standard JSON export.",
                    ),
                },
                None if self.run_live_import => {
                    ("Starting Live Import", "Stay on the login screen.")
                }
                None => match self.progress.stage {
                    CaptureStage::Starting => ("Starting capture", "Stay on the login screen."),
                    CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin => {
                        ("Ready for game login", "Log into the game now.")
                    }
                    CaptureStage::RecoveringKey | CaptureStage::CollectingInventory
                        if self.inventory_delayed() =>
                    {
                        DELAYED
                    }
                    CaptureStage::RecoveringKey => ("Reading game login", "Keep the game open."),
                    CaptureStage::CollectingInventory => (
                        "Collecting inventory",
                        "You don't need to open any inventory screens. Capture stops when everything arrives.",
                    ),
                    CaptureStage::Complete if self.history_pending() => {
                        return self.history_guidance();
                    }
                    CaptureStage::Complete => (
                        "Finishing export",
                        "Everything arrived. Saving your export.",
                    ),
                },
            },
            Run::Failed(_) => {
                if self.run_live_import {
                    ("Live Import backup not saved", "")
                } else {
                    ("Capture could not finish", "")
                }
            }
            Run::Saved(report) => {
                if report.live_import {
                    let status = if has_notes(report) {
                        "Backup saved with notes"
                    } else {
                        "Live Import backup saved"
                    };
                    (
                        status,
                        "If you need it, import the JSON in Zenless Companion → Settings → Upload.",
                    )
                } else {
                    let status = if !report.complete {
                        "Partial export saved"
                    } else if has_notes(report) {
                        "Export saved with notes"
                    } else {
                        "Export saved"
                    };
                    (
                        status,
                        "Import the JSON in Zenless Companion → Settings → Upload.",
                    )
                }
            }
            Run::Idle => {
                let status = if self.validation.blocking.is_some() {
                    "Check capture settings"
                } else if self.settings.options.live_import {
                    "Ready for Live Import"
                } else {
                    "Ready to capture"
                };
                (
                    status,
                    if self.validation.blocking.is_some() {
                        ""
                    } else if self.settings.options.live_import {
                        "Leave the game at its login screen, choose Start capture, then open Zenless Companion."
                    } else {
                        "Leave the game at its login screen, then choose Start capture."
                    },
                )
            }
        };
        Guidance {
            status,
            next_step: next_step.into(),
        }
    }

    /// The gear is in, but a file capture still waits for the pull history.
    fn history_pending(&self) -> bool {
        self.progress
            .pull_history
            .is_some_and(|status| !status.settled())
    }

    fn history_guidance(&self) -> Guidance {
        let (status, next_step) = match self.progress.pull_history {
            Some(Status::Fetching { pulls }) => (
                "Reading your pull history",
                format!("{} pulls so far.", board::grouped(pulls)),
            ),
            Some(Status::Failed) => (
                "Pull history incomplete",
                "Open Search History again to retry, or stop the capture to save without it."
                    .into(),
            ),
            _ => (
                "Open Search History in the game",
                "It’s on the Signal Search screen. To skip this, stop the capture.".into(),
            ),
        };
        Guidance {
            status,
            next_step: next_step.into(),
        }
    }

    /// The board, one row per stage, as the current run stands.
    fn rows(&self) -> Vec<Row> {
        let pulls = match self.run {
            Run::Idle => self.settings.options.pull_history,
            _ => self.run_pull_history,
        };
        Stop::ALL
            .into_iter()
            .filter(|stop| *stop != Stop::Pulls || pulls)
            .map(|stop| self.row(stop))
            .collect()
    }

    /// The pull history while a capture runs and it has not all arrived.
    fn pulls_pending(&self) -> (Mark, &'static str, Option<usize>, Option<Detail>) {
        // In a file capture the instruction under the status says it.
        let ask = |text: &str| self.run_live_import.then(|| Detail::Text(text.to_owned()));
        match self.progress.pull_history {
            Some(Status::Unsupported) => (Mark::Missing, "Not available", None, None),
            Some(Status::Fetching { pulls }) => {
                (Mark::Now, "Receiving", (pulls > 0).then_some(pulls), None)
            }
            Some(Status::Failed) => (
                Mark::Missing,
                "Incomplete",
                None,
                ask("Open Search History again"),
            ),
            _ if self.progress.stage == CaptureStage::Complete => (
                Mark::Now,
                "Waiting for you",
                None,
                ask("Open Search History"),
            ),
            _ => (Mark::Waiting, "Waiting", None, None),
        }
    }

    /// The pull history in a saved file that did not get all of it now. The
    /// file still has what earlier captures put there.
    fn pulls_not_read(&self, breakdown: &Breakdown) -> (Mark, &'static str, Option<Detail>) {
        let kept = breakdown.pulls.map_or(0, RarityCounts::total);
        let (mark, status) = match self.progress.pull_history {
            Some(Status::Unsupported) => (Mark::Missing, "Not available"),
            Some(Status::Fetching { .. } | Status::Failed) => (Mark::Missing, "Incomplete"),
            _ => (Mark::Waiting, "Not received"),
        };
        let detail =
            (kept > 0).then(|| Detail::Text(format!("{} in the file", board::grouped(kept))));
        (mark, status, detail)
    }

    fn row(&self, stop: Stop) -> Row {
        let reached = reached(&self.progress, stop);
        let received = match stop {
            Stop::Section(section) => self.progress.sections[section],
            Stop::Pulls => match self.progress.pull_history {
                Some(Status::Done { pulls, .. }) => Some(pulls),
                _ => None,
            },
            _ => None,
        };
        let made_of = |breakdown| received.and_then(|count| detail(breakdown, stop, count));
        let arrived = (
            Mark::Arrived,
            "Arrived",
            received,
            made_of(&self.progress.breakdown),
        );
        let waiting = |status| (Mark::Waiting, status, None, None);
        let (mark, status, count, detail) = match &self.run {
            Run::Idle => match stop {
                Stop::Login => (Mark::Next, "Next", None, None),
                _ => waiting("Upcoming"),
            },
            Run::Active(_) if reached => arrived,
            Run::Active(worker) if worker.stopping() => match stop {
                Stop::Export if self.run_live_import && self.has_backup_candidate() => {
                    (Mark::Now, "Saving", None, None)
                }
                _ => waiting("Waiting"),
            },
            Run::Active(_) if stop == Stop::Pulls => self.pulls_pending(),
            Run::Active(_) => match (stop, self.progress.stage) {
                (Stop::Login, CaptureStage::Starting) => waiting("Starting"),
                (Stop::Login, CaptureStage::WaitingForTraffic | CaptureStage::WaitingForLogin) => {
                    (Mark::Now, "Waiting for you", None, None)
                }
                (Stop::SessionKey, CaptureStage::RecoveringKey) => {
                    (Mark::Now, "Reading", None, None)
                }
                (Stop::Section(_), CaptureStage::CollectingInventory) => {
                    (Mark::Now, "Receiving", None, None)
                }
                (Stop::Export, CaptureStage::Complete) if self.run_live_import => {
                    if self.has_backup_candidate() {
                        waiting("On Stop")
                    } else {
                        (Mark::Missing, "Not available", None, None)
                    }
                }
                (Stop::Export, CaptureStage::Complete) if self.history_pending() => {
                    waiting("Waiting")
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
                        .map(|name| Detail::Text(name.to_string_lossy().into_owned())),
                ),
                Stop::Section(_) if !reached => (
                    Mark::Missing,
                    "Not received",
                    None,
                    Some(Detail::Text(
                        "Capture again from the login screen to collect it".to_owned(),
                    )),
                ),
                Stop::Section(section) => {
                    let count = report.exported[section];
                    (
                        Mark::Arrived,
                        "Arrived",
                        Some(count),
                        detail(&report.breakdown, stop, count),
                    )
                }
                Stop::Pulls if reached => (
                    Mark::Arrived,
                    "Arrived",
                    received,
                    made_of(&report.breakdown),
                ),
                Stop::Pulls => {
                    let (mark, status, detail) = self.pulls_not_read(&report.breakdown);
                    (mark, status, None, detail)
                }
                // An export exists, so the login was read and its key recovered.
                Stop::Login | Stop::SessionKey => (Mark::Arrived, "Arrived", None, None),
            },
        };
        Row {
            stop,
            mark,
            status,
            arrival: self.arrivals[stop.index()],
            count,
            detail,
        }
    }

    /// The product name and the pages, with Settings at the far end.
    pub(super) fn menu(&mut self, ui: &mut egui::Ui) {
        let free = !self.busy() && !self.close_pending;
        let current = self.page;
        ui.spacing_mut().interact_size.y = 32.0;
        let (left, right) = egui::Sides::new().height(32.0).show(
            ui,
            |ui| {
                ui.label(
                    RichText::new(crate::APP_NAME)
                        .font(bold_font(17.0))
                        .color(HEADING),
                );
                ui.add_space(12.0);
                let mut opened = None;
                ui.spacing_mut().item_spacing.x = 4.0;
                for (page, label) in [(Page::Capture, "Capture"), (Page::Guide, "How it works")] {
                    // Capture stays lit while it is the only page there is.
                    ui.add_enabled_ui(free || page == Page::Capture, |ui| {
                        if kit::menu_entry(ui, None, label, current == page)
                            .on_disabled_hover_text("Available after capture ends.")
                            .clicked()
                        {
                            opened = Some(page);
                        }
                    });
                }
                opened
            },
            |ui| {
                let mut opened = None;
                ui.add_enabled_ui(free, |ui| {
                    if kit::menu_entry(
                        ui,
                        Some(Icon::Settings),
                        "Settings",
                        current == Page::Settings,
                    )
                    .on_disabled_hover_text("Available after capture ends.")
                    .clicked()
                    {
                        opened = Some(Page::Settings);
                    }
                });
                ui.add_space(4.0);
                ui.label(helper_text(&self.version_label))
                    .on_hover_text("Game version targeted by the bundled protocol assets; the installed client version is not detected.");
                opened
            },
        );
        if let Some(page) = left.or(right) {
            self.open(page);
        }
    }

    fn region_field(&mut self, ui: &mut egui::Ui) {
        let label = kit::label(ui, "Region");
        let region = &mut self.settings.options.region;
        let shown = region.clone();
        kit::select(
            "region",
            ui.available_width(),
            shown.as_deref().unwrap_or("Auto-detect"),
        )
        .show_ui(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            kit::select_entry(ui, region, None, "Auto-detect");
            for name in crate::run::regions() {
                kit::select_entry(ui, region, Some(name.into()), name);
            }
        })
        .response
        .labelled_by(label)
        .on_hover_text("Auto-detect selects your region from the game login.");
    }

    fn capture_button(&mut self, ui: &mut egui::Ui) {
        let ready = self.validation.blocking.is_none() && !self.close_pending;
        let (label, enabled) = match &self.run {
            Run::Active(worker) if worker.stopping() => ("Stopping…", false),
            Run::Active(_) => ("Stop capture", true),
            Run::Idle => ("Start capture", ready),
            Run::Failed(_) | Run::Saved(_) => ("Start new capture", ready),
        };
        let busy = self.busy();
        let size = vec2(ui.available_width(), 46.0);
        let button =
            egui::Button::new(RichText::new(label).font(semibold_font(15.0))).min_size(size);
        let add = |ui: &mut egui::Ui| {
            ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
                .inner
        };
        // Brass marks the next step: starting a capture, or, once an export
        // is saved, opening its folder. Stopping is the neutral control.
        let response = if busy || matches!(self.run, Run::Saved(_)) {
            add(ui)
        } else {
            kit::primary(ui, add)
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

    fn recording_note(&mut self, ui: &mut egui::Ui) {
        if self.settings.record && !self.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.label(helper_text("Diagnostic recording is on."));
                if kit::link(ui, "Turn off").clicked() {
                    self.settings.record = false;
                }
            });
        }
    }

    /// Why a capture cannot start, right above the start action.
    fn blocking_problem(&mut self, ui: &mut egui::Ui) {
        if let Some(problem) = &self.validation.blocking {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 20.0), egui::Sense::hover());
                Icon::CircleAlert.paint(ui.painter(), rect.center(), 16.0, theme::ERROR);
                ui.add(egui::Label::new(helper_text(problem).color(theme::TEXT)).wrap());
            });
            // Offered only when the fix is on that page; an export problem is
            // fixed in the field right here.
            if self.validation.in_settings && kit::link(ui, "Review settings").clicked() {
                self.open(Page::Settings);
            }
        }
    }

    /// What a capture needs to know, with its start and stop below.
    fn setup(&mut self, ui: &mut egui::Ui) {
        let editable = !self.busy() && !self.close_pending;
        egui::Panel::bottom("capture_actions")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                top: 12,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                self.recording_note(ui);
                self.blocking_problem(ui);
                self.capture_button(ui);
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
                    ui.add_space(16.0);
                    kit::rule(ui, ui.cursor().min.y);
                    ui.add_space(12.0);
                    kit::switch_row(
                        ui,
                        &mut self.settings.options.live_import,
                        "Live Import",
                        "Syncs Zenless Companion until you stop.",
                    );
                });
            });
    }

    /// The setup on the left, the board on the right and the log below both.
    pub(super) fn capture_view(&mut self, ui: &mut egui::Ui, compact: bool) {
        let margin = margin(compact);
        let available = ui.available_height();
        let log_height = if self.log.is_empty() {
            EMPTY_LOG_HEIGHT
        } else {
            (available - self.board_height.max(SETUP_MIN_HEIGHT)).max(LOG_MIN_HEIGHT)
        };
        egui::Panel::bottom("log")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(log_height)
            .frame(
                egui::Frame::NONE
                    .fill(STRIP)
                    .inner_margin(egui::Margin::symmetric(margin, 12)),
            )
            .show(ui, |ui| self.log_strip(ui));

        let (width, gap) = if compact { (236.0, 24) } else { (304.0, 40) };
        egui::Panel::left("setup")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(width + f32::from(margin))
            .frame(
                egui::Frame::NONE
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin {
                        left: margin,
                        right: 0,
                        top: 10,
                        bottom: 20,
                    }),
            )
            .show(ui, |ui| self.setup(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin {
                        left: gap,
                        right: margin,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                // A solid bar: when the board has to scroll, that is visible.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                let output = egui::ScrollArea::vertical()
                    .id_salt("board_scroll")
                    .auto_shrink([false, false])
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| self.board(ui, compact));
                let height = output.content_size.y;
                if (height - self.board_height).abs() > 0.5 {
                    self.board_height = height;
                    ui.ctx().request_repaint();
                }
            });
    }

    /// Where the run stands, what to do next, and every stage's own row.
    fn board(&mut self, ui: &mut egui::Ui, compact: bool) {
        let guidance = self.guidance();
        let mut opened = None;
        let size = if compact { 36.0 } else { 44.0 };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(display(guidance.status, size));
            let words = match self.run {
                Run::Idle | Run::Active(_) => "",
                Run::Saved(_) => "in",
                Run::Failed(_) => "after",
            };
            if !words.is_empty() {
                ui.label(display(words, size).color(MUTED));
            }
            if !matches!(self.run, Run::Idle) {
                let seconds = self.elapsed.as_secs();
                board::figures_label(
                    ui,
                    &format!("{}:{:02}", seconds / 60, seconds % 60),
                    display_font(size),
                    MUTED,
                    "Capture time",
                )
                .on_hover_text("How long this capture ran.");
            }
        });
        if !guidance.next_step.is_empty() {
            ui.add(egui::Label::new(body_text(guidance.next_step)).wrap());
        }
        if let Run::Saved(report) = &self.run {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if kit::primary(ui, |ui| {
                    ui.add(kit::icon_button(Icon::FolderOpen, "Open export folder"))
                })
                .clicked()
                {
                    opened = crate::platform::open_folder(&report.out).err();
                }
                if ui
                    .add(kit::icon_button(Icon::Copy, "Copy path"))
                    .on_hover_text(report.out.display().to_string())
                    .clicked()
                {
                    ui.ctx().copy_text(report.out.display().to_string());
                }
            });
        }
        if let Run::Failed(error) = &self.run {
            ui.add_space(2.0);
            kit::notice(ui, Tone::Error, error);
        }
        if self.offers_update()
            && kit::link(ui, "Get the latest version")
                .on_hover_text(RELEASES_URL)
                .clicked()
        {
            opened = crate::platform::open_url(RELEASES_URL).err();
        }
        if let Some(error) = opened {
            self.notice = Some(error);
        }
        if let Some(notice) = &self.notice {
            ui.add_space(2.0);
            kit::notice(ui, Tone::Warning, notice);
        }
        ui.add_space(if compact { 10.0 } else { 14.0 });
        let metrics = if compact {
            Metrics::COMPACT
        } else {
            Metrics::WIDE
        };
        ui.scope(|ui| board::show(ui, &self.rows(), metrics));
        if matches!(self.run, Run::Active(_))
            && let Some(live) = self.progress.live.as_ref()
        {
            ui.add_space(8.0);
            for (index, (mark, text)) in live_status_lines(live).into_iter().enumerate() {
                if index == 0 {
                    connection_line(ui, mark, text)
                        .on_hover_text(format!("Allowed sites: {}", self.run_sites));
                } else {
                    kit::notice(ui, Tone::Warning, text);
                }
            }
        }
        if let Run::Saved(report) = &self.run {
            for note in saved_notes(report) {
                ui.add_space(8.0);
                kit::notice(ui, Tone::Warning, note);
            }
        }
        ui.add_space(16.0);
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

    /// The first-run explanation, beside the Agent.
    pub(super) fn guide_view(&mut self, ui: &mut egui::Ui, compact: bool) {
        let margin = margin(compact);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin {
                        left: margin,
                        right: margin,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("guide_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(720.0));
                        self.guide(ui, compact);
                    });
            });
    }

    fn guide(&mut self, ui: &mut egui::Ui, compact: bool) {
        ui.add_space(if compact { 4.0 } else { 16.0 });
        ui.label(display("How a capture works", page_heading(compact)));
        ui.add_space(if compact { 6.0 } else { 14.0 });
        let space = if compact { 12.0 } else { 18.0 };
        for (index, (title, text)) in STEPS.into_iter().enumerate() {
            kit::rule(ui, ui.cursor().min.y);
            ui.add_space(space);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (cell, _) = ui.allocate_exact_size(vec2(44.0, 40.0), egui::Sense::hover());
                ui.painter().text(
                    cell.left_center(),
                    egui::Align2::LEFT_CENTER,
                    index + 1,
                    display_font(40.0),
                    MUTED,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(
                        RichText::new(title)
                            .font(semibold_font(17.0))
                            .color(HEADING),
                    );
                    ui.add(egui::Label::new(body_text(text).color(MUTED)).wrap());
                });
            });
            ui.add_space(space);
        }
        kit::rule(ui, ui.cursor().min.y);
        ui.add_space(space + 6.0);
        let button = egui::Button::new(theme::action("Go to capture")).min_size(vec2(0.0, 40.0));
        if kit::primary(ui, |ui| ui.add(button)).clicked() {
            self.open(Page::Capture);
        }
        ui.add_space(16.0);
    }

    /// The log in the band along the end of the window.
    fn log_strip(&mut self, ui: &mut egui::Ui) {
        let path = self
            .log_path
            .clone()
            .unwrap_or_else(|| self.settings.log.resolved(&self.cwd));
        let empty = self.log.is_empty();
        let busy = self.busy();
        let note = self.log.overflow_note();
        let mut open_folder = false;
        egui::Sides::new().height(36.0).shrink_left().show(
            ui,
            |ui| {
                ui.label(display("Log", 26.0));
                ui.add_space(6.0);
                if empty {
                    let text = if busy {
                        "Waiting for the next capture update…"
                    } else {
                        "Capture progress and warnings will appear here."
                    };
                    ui.add(egui::Label::new(helper_text(text)).truncate());
                } else if let Some(note) = note {
                    ui.add(egui::Label::new(helper_text(&note).color(WARNING)).truncate())
                        .on_hover_text(note);
                }
            },
            |ui| {
                if !empty {
                    self.log.follow_switch(ui);
                    ui.add_space(4.0);
                }
                kit::ghost(ui, |ui| {
                    open_folder = ui
                        .button(theme::action("Log folder"))
                        .on_hover_text(path.display().to_string())
                        .clicked();
                    if !empty {
                        self.log.actions(ui);
                    }
                });
            },
        );
        if open_folder && let Err(error) = crate::platform::open_folder(&path) {
            self.notice = Some(error);
        }
        if !empty {
            ui.add_space(4.0);
            self.log.show(ui);
        }
    }
}

/// Which copy of Zenless Companion the capture is talking to.
fn connection_line(ui: &mut egui::Ui, mark: Mark, text: String) -> egui::Response {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 20.0), egui::Sense::hover());
        mark.paint(ui.painter(), rect.center());
        ui.add(egui::Label::new(helper_text(text)).wrap())
    })
    .inner
}

/// Live Import connection and health shown on the board while active. The
/// second line appears only when the inventory cannot be kept in sync.
fn live_status_lines(live: &LiveSnapshot) -> Vec<(Mark, String)> {
    let (mark, mut text) = if let Some(origin) = &live.active_origin {
        let text = if live.standby_clients > 0 {
            format!(
                "Live Import {} · Connected to {origin} ({} standby)",
                live.endpoint, live.standby_clients
            )
        } else {
            format!("Live Import {} · Connected to {origin}", live.endpoint)
        };
        (Mark::Arrived, text)
    } else {
        (
            Mark::Next,
            format!(
                "Live Import {} · Waiting for Zenless Companion",
                live.endpoint
            ),
        )
    };
    if live.published_seq > 0 {
        text.push_str(&format!(" · Update {}", live.published_seq));
    }
    let connection = (mark, text);
    let health = match &live.health {
        LiveHealth::OutOfDate { reason, detail, .. } => {
            let cause = live
                .health
                .unknown_items()
                .map_or_else(|| detail.clone(), ToString::to_string);
            let backup = if live.has_backup_candidate {
                " The earlier inventory will still be saved on Stop."
            } else {
                ""
            };
            (
                Mark::Missing,
                format!("Out of date ({}): {cause}.{backup}", reason.label()),
            )
        }
        LiveHealth::UnverifiableAccount => (
            Mark::Missing,
            "No live sync or backup for this login.".to_owned(),
        ),
        LiveHealth::WaitingForLogin
        | LiveHealth::RecoveringKey
        | LiveHealth::CollectingInventory
        | LiveHealth::Live => return vec![connection],
    };
    vec![connection, health]
}

/// Anything about a saved export that the user should read before importing it.
fn has_notes(report: &RunReport) -> bool {
    report.skipped > 0 || report.failure().is_some()
}

/// What the `count` items of a stage are made of.
fn detail(breakdown: &Breakdown, stop: Stop, count: usize) -> Option<Detail> {
    if count == 0 {
        return None;
    }
    let ranks = match stop {
        Stop::Section(Section::Discs) => breakdown.discs,
        Stop::Section(Section::Wengines) => breakdown.wengines,
        Stop::Pulls => breakdown.pulls,
        // The bundled game data has no agent rank; the level cap is exported.
        Stop::Section(Section::Agents) => {
            return Some(Detail::Text(format!(
                "{} at Lv. {MAX_LEVEL}",
                board::grouped(breakdown.agents_at_max_level)
            )));
        }
        Stop::Login | Stop::SessionKey | Stop::Export => None,
    };
    ranks.map(Detail::Ranks)
}

/// The caveats of a saved export, each as one sentence.
fn saved_notes(report: &RunReport) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(error) = report.failure() {
        let saved_what = if report.live_import {
            "The last complete, validated inventory was saved."
        } else {
            "The inventory received so far was saved."
        };
        notes.push(format!("Capture stopped early: {error}. {saved_what}"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::desktop;
    use crate::inventory::PerSection;

    #[test]
    fn a_stage_is_reached_only_once_the_snapshot_says_so() {
        let mut progress = CaptureSnapshot {
            stage: CaptureStage::WaitingForLogin,
            ..CaptureSnapshot::default()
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
    fn a_file_capture_waits_for_the_pull_history_in_words() {
        let ctx = egui::Context::default();
        let mut desktop = desktop(false);
        let complete = |pull_history| CaptureSnapshot {
            capture_session: 1,
            stage: CaptureStage::Complete,
            pull_history,
            ..CaptureSnapshot::default()
        };
        desktop.start_test_run(&ctx, complete(Some(Status::Waiting)));
        assert!(desktop.guidance().status.contains("Search History"));
        assert_eq!(desktop.row(Stop::Export).status, "Waiting");
        desktop.progress = complete(Some(Status::Fetching { pulls: 1240 }));
        assert_eq!(desktop.guidance().next_step, "1,240 pulls so far.");
        desktop.progress = complete(Some(Status::Failed));
        assert!(desktop.guidance().next_step.contains("retry"));
        for settled in [
            None,
            Some(Status::Done {
                pulls: 1240,
                new: 12,
            }),
        ] {
            desktop.progress = complete(settled);
            assert_eq!(desktop.guidance().status, "Finishing export");
            assert_eq!(desktop.row(Stop::Export).status, "Saving");
        }
        desktop.request_stop();
        desktop.poll_to_end(&ctx);
    }

    #[test]
    fn a_running_capture_shows_what_arrived_and_how_the_pull_history_stands() {
        let ctx = egui::Context::default();
        let mut desktop = desktop(true);
        assert_eq!(desktop.rows().len(), Stop::ALL.len() - 1);
        desktop.settings.options.pull_history = true;
        assert_eq!(desktop.rows().len(), Stop::ALL.len());

        let ranks = |s, a, b| Some(RarityCounts { s, a, b });
        let at = |status, pulls| CaptureSnapshot {
            capture_session: 1,
            stage: CaptureStage::Complete,
            sections: PerSection {
                discs: Some(301),
                agents: Some(45),
                wengines: Some(170),
            },
            breakdown: Breakdown {
                discs: ranks(301, 0, 0),
                wengines: ranks(23, 147, 0),
                agents_at_max_level: 30,
                pulls,
            },
            pull_history: Some(status),
            ..CaptureSnapshot::default()
        };
        desktop.run_live_import = true;
        desktop.run_pull_history = true;
        let (progress, _) = desktop.start_test_run(&ctx, at(Status::Waiting, None));
        let detail = |desktop: &Desktop, stop| desktop.row(stop).detail;
        assert_eq!(
            detail(&desktop, Stop::Section(Section::Wengines)),
            ranks(23, 147, 0).map(Detail::Ranks)
        );
        assert_eq!(
            detail(&desktop, Stop::Section(Section::Agents)),
            Some(Detail::Text("30 at Lv. 60".into()))
        );
        let row = desktop.row(Stop::Pulls);
        assert_eq!((row.mark, row.status), (Mark::Now, "Waiting for you"));
        assert!(row.detail.is_some());

        desktop.progress = at(Status::Fetching { pulls: 240 }, None);
        let row = desktop.row(Stop::Pulls);
        assert_eq!((row.status, row.count), ("Receiving", Some(240)));
        desktop.progress = at(Status::Failed, None);
        assert_eq!(desktop.row(Stop::Pulls).status, "Incomplete");

        let done = Status::Done {
            pulls: 1446,
            new: 6,
        };
        *progress.lock().unwrap() = at(done, ranks(26, 173, 1247));
        desktop.poll(&ctx);
        let row = desktop.row(Stop::Pulls);
        assert_eq!((row.status, row.count), ("Arrived", Some(1446)));
        assert_eq!(row.detail, ranks(26, 173, 1247).map(Detail::Ranks));
        assert!(row.arrival.is_some());

        // Search History was opened again: the row starts over.
        *progress.lock().unwrap() = at(Status::Fetching { pulls: 0 }, None);
        desktop.poll(&ctx);
        let row = desktop.row(Stop::Pulls);
        assert_eq!((row.status, row.count), ("Receiving", None));
        assert!(row.arrival.is_none());

        // Pulls from an earlier capture are named, never passed off as new.
        desktop.progress = at(Status::Waiting, None);
        let (mark, status, detail) = desktop.pulls_not_read(&Breakdown {
            pulls: ranks(26, 173, 1247),
            ..Breakdown::default()
        });
        assert_eq!((mark, status), (Mark::Waiting, "Not received"));
        assert_eq!(detail, Some(Detail::Text("1,446 in the file".into())));
        desktop.request_stop();
        desktop.poll_to_end(&ctx);
    }

    #[test]
    fn a_login_without_inventory_asks_for_another_one() {
        use crate::inventory::LiveHealth;

        let ctx = egui::Context::default();
        for live_import in [false, true] {
            let at = |capture_session, stage, health| CaptureSnapshot {
                capture_session,
                stage,
                live: live_import.then(|| LiveSnapshot {
                    endpoint: String::new(),
                    health,
                    active_origin: None,
                    standby_clients: 0,
                    published_seq: 0,
                    has_backup_candidate: false,
                }),
                ..CaptureSnapshot::default()
            };
            let reading = at(1, CaptureStage::RecoveringKey, LiveHealth::RecoveringKey);
            let collecting = |session| {
                at(
                    session,
                    CaptureStage::CollectingInventory,
                    LiveHealth::CollectingInventory,
                )
            };
            let mut desktop = desktop(live_import);
            let (progress, _) = desktop.start_test_run(&ctx, reading);
            let hint = |desktop: &Desktop| {
                let guidance = desktop.guidance();
                assert_eq!(
                    guidance.status == "No full inventory yet",
                    guidance.next_step.contains("log into the game again")
                );
                guidance.status == "No full inventory yet"
            };
            let wait = |desktop: &mut Desktop, duration| {
                desktop.elapsed = desktop.awaiting_since.unwrap() + duration;
            };
            wait(&mut desktop, INVENTORY_DELAY - Duration::from_millis(1));
            assert!(!hint(&desktop));
            wait(&mut desktop, INVENTORY_DELAY);
            assert!(hint(&desktop));
            // The key does not start the time again.
            *progress.lock().unwrap() = collecting(1);
            let since = desktop.awaiting_since;
            desktop.poll(&ctx);
            assert_eq!(desktop.awaiting_since, since);

            // Every login gets its own time, and the inventory ends the wait.
            *progress.lock().unwrap() = collecting(2);
            desktop.poll(&ctx);
            assert!(!hint(&desktop));
            wait(&mut desktop, INVENTORY_DELAY);
            assert!(hint(&desktop));
            *progress.lock().unwrap() = at(2, CaptureStage::Complete, LiveHealth::Live);
            desktop.poll(&ctx);
            assert!(desktop.awaiting_since.is_none() && !hint(&desktop));
            desktop.request_stop();
            desktop.poll_to_end(&ctx);
        }
    }

    #[test]
    fn live_import_guidance_status_lines_and_rows_cover_states_and_login_copy() {
        use crate::inventory::{LiveHealth, OutOfDateReason};
        use crate::pipeline::LiveSnapshot;
        use crate::run::CaptureEnd;

        assert!(
            STEPS
                .iter()
                .any(|(_, body)| body.contains("don't need to open any inventory screens"))
        );

        let mut desktop = desktop(true);
        assert!(
            desktop
                .guidance()
                .next_step
                .contains("open Zenless Companion")
        );

        // Waiting for login / browser
        let waiting = LiveSnapshot {
            endpoint: "ws://127.0.0.1:23314/ws".into(),
            health: LiveHealth::WaitingForLogin,
            active_origin: None,
            standby_clients: 0,
            published_seq: 0,
            has_backup_candidate: false,
        };
        let lines = live_status_lines(&waiting);
        assert!(lines[0].1.contains("ws://127.0.0.1:23314/ws"));
        assert!(lines[0].1.contains("Waiting for Zenless Companion"));
        assert_eq!(lines.len(), 1);

        // Live streaming with connected browser + standby
        let live = LiveSnapshot {
            endpoint: "ws://127.0.0.1:23314/ws".into(),
            health: LiveHealth::Live,
            active_origin: Some("http://localhost:4300".into()),
            standby_clients: 2,
            published_seq: 3,
            has_backup_candidate: true,
        };
        let live_lines = live_status_lines(&live);
        assert!(live_lines[0].1.contains("http://localhost:4300"));
        assert!(live_lines[0].1.contains("2 standby"));
        assert!(live_lines[0].1.ends_with("Update 3"));
        assert_eq!(live_lines.len(), 1);

        // OutOfDate names the cause; the guidance says to log in again
        let stale = LiveSnapshot {
            health: LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                detail: "missed reads".into(),
            },
            ..live.clone()
        };
        let stale_lines = live_status_lines(&stale);
        assert_eq!(stale_lines[1].0, Mark::Missing);
        assert!(stale_lines[1].1.contains("missed reads"));

        // Unknown items point to an app update instead
        let outdated = LiveSnapshot {
            health: crate::testutil::unknown_agent_health(9999),
            ..live.clone()
        };
        let (mark, text) = &live_status_lines(&outdated)[1];
        assert_eq!(*mark, Mark::Missing);
        assert!(text.starts_with("Out of date (unknown game items): Agent 9999. "));
        assert!(text.contains("will still be saved on Stop"));
        assert!(!text.contains("Log into the game again"));

        // Unverifiable points to JSON fallback
        let unverifiable = LiveSnapshot {
            health: LiveHealth::UnverifiableAccount,
            has_backup_candidate: false,
            ..live.clone()
        };
        let unv_lines = live_status_lines(&unverifiable);
        assert!(unv_lines[1].1.contains("No live sync or backup"));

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

        // Sections are received together, and the Export row waits on Stop
        // during Live Import runs.
        let ctx = egui::Context::default();
        desktop.start_test_run(
            &ctx,
            CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::CollectingInventory,
                sections: PerSection::default(),
                live: Some(waiting),
                ..CaptureSnapshot::default()
            },
        );
        let disc_row = desktop.row(Stop::Section(Section::Discs));
        assert_eq!(disc_row.status, "Receiving");

        desktop.progress = CaptureSnapshot {
            capture_session: 1,
            stage: CaptureStage::Complete,
            sections: report.exported.map(Some),
            live: Some(LiveSnapshot {
                active_origin: None,
                standby_clients: 0,
                ..live.clone()
            }),
            ..CaptureSnapshot::default()
        };
        assert!(desktop.guidance().next_step.contains("save a backup"));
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
        assert_eq!(desktop.guidance().status, "Zenless Companion connected");
        assert!(desktop.guidance().next_step.contains("Link your database"));
        desktop.request_stop();
        assert_eq!(desktop.row(Stop::Export).status, "Saving");
        assert_eq!(desktop.guidance().status, "Stopping Live Import");

        // After a failed run the link needs a message that explains it: a
        // backup that could not be written is not about unknown items.
        desktop.poll_to_end(&ctx);
        desktop.progress.live = Some(outdated);
        assert!(!desktop.offers_update());
    }

    #[test]
    fn empty_inventory_can_sync_but_stop_has_no_backup_even_after_an_unknown_item() {
        let ctx = egui::Context::default();
        let mut desktop = desktop(true);
        let empty = LiveSnapshot {
            endpoint: "ws://127.0.0.1:23314/ws".into(),
            health: LiveHealth::Live,
            active_origin: None,
            standby_clients: 0,
            published_seq: 1,
            has_backup_candidate: false,
        };
        let (progress, _) = desktop.start_test_run(
            &ctx,
            CaptureSnapshot {
                capture_session: 1,
                stage: CaptureStage::Complete,
                sections: PerSection::<usize>::default().map(Some),
                live: Some(empty.clone()),
                ..CaptureSnapshot::default()
            },
        );
        let guidance = desktop.guidance();
        assert_eq!(guidance.status, "Live Import ready");
        assert!(guidance.next_step.contains("sync"));
        assert!(guidance.next_step.contains("nothing to back up"));
        assert_eq!(live_status_lines(&empty).len(), 1);
        let export = desktop.row(Stop::Export);
        assert_eq!(export.mark, Mark::Missing);
        assert_eq!(export.status, "Not available");

        progress.lock().unwrap().live.as_mut().unwrap().health =
            crate::testutil::unknown_agent_health(9999);
        desktop.poll(&ctx);
        assert!(desktop.offers_update());
        desktop.request_stop();
        assert_eq!(desktop.row(Stop::Export).status, "Waiting");
        assert!(desktop.guidance().next_step.contains("untouched"));
        desktop.poll_to_end(&ctx);
        assert!(matches!(desktop.run, Run::Failed(_)));
        assert!(desktop.offers_update());
    }
}
