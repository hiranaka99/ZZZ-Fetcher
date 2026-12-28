//! The transcript: a bounded, virtualized, horizontally scrollable log.
use super::log_sink::LogEvent;
use super::theme::{ERROR, LOG_FONT_SIZE, MUTED, TEXT, WARNING, action};
use crate::pipeline::CaptureSnapshot;
use crate::run::{CaptureEnd, RunReport};
use eframe::egui::{self, Color32, FontId};
use std::collections::VecDeque;
use tracing::Level;

const MAX_LINES: usize = 2000;
const ROW_HEIGHT: f32 = 20.0;
const ROW_SPACING: f32 = 3.0;

/// The time as the window's log writes it, matching the board's clock.
pub fn clock_time(at: chrono::DateTime<chrono::Local>) -> String {
    at.format("%H:%M:%S").to_string()
}

/// Keep routine timestamps and INFO labels quieter than the message.
fn muted_prefix(text: &str) -> usize {
    let bytes = text.as_bytes();
    let timed = bytes.len() > 8
        && bytes[8] == b' '
        && bytes[..8].iter().enumerate().all(|(index, byte)| {
            if index == 2 || index == 5 {
                *byte == b':'
            } else {
                byte.is_ascii_digit()
            }
        });
    if !timed {
        0
    } else if text[8..].starts_with("  INFO ") {
        8 + "  INFO ".len()
    } else {
        8
    }
}

struct Line {
    text: String,
    color: Color32,
    /// Zero until measured.
    width: f32,
}

pub struct LogView {
    lines: VecDeque<Line>,
    /// How many leading lines have a measured width. Fonts exist only while a
    /// frame is drawn, so lines are measured when shown, not when pushed.
    measured: usize,
    widest: f32,
    /// The widest line may have been trimmed; recompute before the next draw.
    widest_stale: bool,
    trimmed: usize,
    dropped: usize,
    follow: bool,
    jump_to_tail: bool,
}

impl Default for LogView {
    fn default() -> Self {
        Self {
            lines: VecDeque::new(),
            measured: 0,
            widest: 0.0,
            widest_stale: false,
            trimmed: 0,
            dropped: 0,
            follow: true,
            jump_to_tail: false,
        }
    }
}

impl LogView {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn push(&mut self, text: String, color: Color32) {
        self.lines.push_back(Line {
            text,
            color,
            width: 0.0,
        });
        if self.lines.len() > MAX_LINES
            && let Some(removed) = self.lines.pop_front()
        {
            self.widest_stale |= removed.width >= self.widest;
            self.measured = self.measured.saturating_sub(1);
            self.trimmed += 1;
        }
    }

    pub fn push_event(&mut self, event: LogEvent) {
        let color = match event.level {
            Level::ERROR => ERROR,
            Level::WARN => WARNING,
            Level::INFO => TEXT,
            _ => MUTED,
        };
        for line in event.text.lines() {
            self.push(line.trim_end_matches('\r').to_owned(), color);
        }
    }

    /// Append the outcome after draining the worker queue, even if it filled up.
    pub(super) fn saved(&mut self, time: &str, report: &RunReport, snapshot: &CaptureSnapshot) {
        if matches!(report.end, CaptureEnd::TimedOut) {
            self.push(
                format!("{time}  WARN Capture reached the time limit."),
                WARNING,
            );
        }
        let kind = if report.live_import {
            self.push(format!("{time}  INFO Included {}.", report.exported), TEXT);
            "Live Import backup"
        } else if report.complete {
            "Export"
        } else {
            let missing: Vec<_> = snapshot
                .sections
                .iter()
                .filter_map(|(section, count)| count.is_none().then_some(section.plural()))
                .collect();
            self.push(
                format!(
                    "{time}  WARN Missing {}. Start a new capture before logging in again.",
                    missing.join(" and ")
                ),
                WARNING,
            );
            "Partial export"
        };
        let name = report
            .out
            .file_name()
            .unwrap_or(report.out.as_os_str())
            .to_string_lossy();
        self.push(format!("{time}  INFO {kind} saved: {name}"), TEXT);
        // Keep the last warning beside the filename in compact windows.
        if !report.live_import
            && report.complete
            && report.skipped == 0
            && matches!(report.end, CaptureEnd::Completed)
        {
            self.push(
                format!(
                    "{time}  INFO Import the JSON in Zenless Optimizer under Settings → Upload."
                ),
                TEXT,
            );
        }
    }

    /// Record events the worker could not queue; they exist only in the log file.
    pub fn note_dropped(&mut self, dropped: usize) {
        if dropped != 0 {
            self.dropped += dropped;
            let messages = if dropped == 1 { "message" } else { "messages" };
            self.push(
                format!(
                    "{}  WARN Skipped {dropped} {messages} here. See the log file for details.",
                    clock_time(chrono::Local::now())
                ),
                WARNING,
            );
        }
    }

    /// Resume auto-scroll and move to the newest line on the next draw.
    pub fn follow_tail(&mut self) {
        self.follow = true;
        self.jump_to_tail = true;
    }

    /// Auto-scroll, clear and copy controls, added from the right edge inward
    /// so they read Copy log, Clear view, Auto-scroll.
    pub fn controls(&mut self, ui: &mut egui::Ui) {
        let has_lines = !self.is_empty();
        if ui.checkbox(&mut self.follow, "Auto-scroll").changed() && self.follow {
            self.jump_to_tail = true;
        }
        if ui
            .add_enabled(has_lines, egui::Button::new(action("Clear view")))
            .on_hover_text("Clears the displayed lines. Your log file and exports are kept.")
            .clicked()
        {
            *self = Self {
                dropped: self.dropped,
                follow: self.follow,
                ..Self::default()
            };
        }
        if ui
            .add_enabled(has_lines, egui::Button::new(action("Copy log")))
            .on_hover_text(
                "Copy the messages in this view. The log file also includes technical details.",
            )
            .clicked()
        {
            let mut text = String::new();
            for line in &self.lines {
                text.push_str(&line.text);
                text.push('\n');
            }
            ui.ctx().copy_text(text);
        }
    }

    /// Says how much of the session is not on screen, if anything is missing.
    pub fn overflow_note(&self) -> Option<String> {
        let mut notes = Vec::new();
        match self.trimmed {
            0 => {}
            1 => notes.push("1 older line hidden".to_owned()),
            count => notes.push(format!("{count} older lines hidden")),
        }
        match self.dropped {
            0 => {}
            1 => notes.push("1 message skipped".to_owned()),
            count => notes.push(format!("{count} messages skipped")),
        }
        (!notes.is_empty()).then(|| format!("{}. See the log file for details.", notes.join(" · ")))
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.measure(ui.ctx());
        let row_height = ui
            .text_style_height(&egui::TextStyle::Monospace)
            .max(ROW_HEIGHT);
        let mut scroll = egui::ScrollArea::both()
            .id_salt("real_transcript")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .max_height(ui.available_height().max(0.0))
            .stick_to_bottom(self.follow)
            .animated(false);
        if self.jump_to_tail {
            // Keep the initial offset finite: virtualization chooses rows
            // before the scroll area clamps an out-of-range offset.
            let content_height = self.lines.len() as f32 * (row_height + ROW_SPACING);
            scroll =
                scroll.vertical_scroll_offset((content_height - ui.available_height()).max(0.0));
            self.jump_to_tail = false;
        }
        // Width measurement is monospaced; leave a small gutter for font
        // fallback/kerning differences so the final glyph is reachable.
        let width = self.widest + 24.0;
        ui.spacing_mut().item_spacing.y = ROW_SPACING;
        scroll.show_rows(ui, row_height, self.lines.len(), |ui, rows| {
            ui.set_min_width(width);
            for line in self.lines.range(rows) {
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(width.max(ui.available_width()), row_height),
                    egui::Sense::hover(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, line.text.as_str())
                });
                if line.width > ui.clip_rect().width() {
                    response.on_hover_text(line.text.as_str());
                }
                // Refresh only visible text through egui's layout cache:
                // moving across DPI scales or atlas resets stays correct.
                let font = FontId::monospace(LOG_FONT_SIZE);
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = f32::INFINITY;
                let (prefix, event) = line.text.split_at(muted_prefix(&line.text));
                for (part, color) in [(prefix, MUTED), (event, line.color)] {
                    job.append(part, 0.0, egui::TextFormat::simple(font.clone(), color));
                }
                let galley = ui.painter().layout_job(job);
                let origin =
                    rect.min + egui::vec2(0.0, ((row_height - galley.size().y) * 0.5).max(0.0));
                ui.painter().galley(origin, galley, line.color);
            }
        });
    }

    fn measure(&mut self, ctx: &egui::Context) {
        let font = FontId::monospace(LOG_FONT_SIZE);
        ctx.fonts_mut(|fonts| {
            for line in self.lines.iter_mut().skip(self.measured) {
                line.width = line
                    .text
                    .chars()
                    .map(|character| fonts.glyph_width(&font, character))
                    .sum();
                self.widest = self.widest.max(line.width);
            }
        });
        self.measured = self.lines.len();
        if self.widest_stale {
            self.widest = self.lines.iter().map(|line| line.width).fold(0.0, f32::max);
            self.widest_stale = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_lines_and_counts_the_rest() {
        let mut log = LogView::default();
        assert!(log.overflow_note().is_none());
        for n in 0..MAX_LINES + 2 {
            log.push(format!("line {n}"), TEXT);
        }
        log.note_dropped(0);
        assert_eq!(log.lines.len(), MAX_LINES);
        assert_eq!(log.lines[0].text, "line 2");
        log.note_dropped(4);
        let note = log.overflow_note().unwrap();
        assert!(note.contains("3 older lines hidden"), "{note}");
        assert!(note.contains("4 messages skipped"), "{note}");
    }

    #[test]
    fn timestamps_and_info_are_dimmed_but_warnings_stand_out() {
        assert_eq!(muted_prefix("21:03:12  INFO Received 912 Drive Discs."), 15);
        assert_eq!(muted_prefix("21:03:12  WARN Missing Agents."), 8);
        assert_eq!(muted_prefix("21:03:12 ERROR No items to export."), 8);
        assert_eq!(muted_prefix("21:03:12"), 0);
        assert_eq!(muted_prefix("Capture 3 · 2026-11-25 21:01:52"), 0);
        assert_eq!(muted_prefix("2026-11-25T20:03:12Z  INFO late"), 0);
        assert_eq!(muted_prefix("é1:03:12  INFO not a time"), 0);
    }

    #[test]
    fn partial_export_distinguishes_empty_sections_from_missing_ones() {
        let mut log = LogView::default();
        let mut snapshot = CaptureSnapshot::default();
        snapshot.sections.agents = Some(0);
        snapshot.sections.discs = Some(5);
        let report = RunReport {
            out: std::path::PathBuf::from("a long folder name").join("gear.json"),
            exported: snapshot.sections.map(Option::unwrap_or_default),
            breakdown: Default::default(),
            skipped: 0,
            complete: false,
            live_import: false,
            end: CaptureEnd::TimedOut,
        };
        log.saved("21:05:07", &report, &snapshot);
        assert!(log.lines[0].text.contains("time limit"));
        assert!(log.lines[1].text.contains("Missing W-Engines."));
        assert_eq!(log.lines[1].color, WARNING);
        assert_eq!(
            log.lines.back().unwrap().text,
            "21:05:07  INFO Partial export saved: gear.json"
        );
    }

    #[test]
    fn multi_line_events_become_separate_rows_without_carriage_returns() {
        let mut log = LogView::default();
        log.push_event(LogEvent {
            text: "first\r\nsecond\n".into(),
            level: Level::WARN,
        });
        let rows: Vec<_> = log.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(rows, ["first", "second"]);
        assert!(log.lines.iter().all(|line| line.color == WARNING));
    }
}
