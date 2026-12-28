//! The board: one row per capture stage, painted from plain data. The steps
//! are plain lines; the three inventory sections are set like lines on a
//! poster, with the count leading.
use super::kit::Icon;
use super::theme::{
    ACCENT, BORDER, ERROR, HEADING, MUTED, RANK_A, RANK_B, RANK_S, SUCCESS, TEXT, WARNING,
    display_font, medium_font, semibold_font, text_font,
};
use crate::export::RarityCounts;
use crate::inventory::Section;
use eframe::egui::{self, Color32, FontId, Rect, Stroke, pos2, text::LayoutJob, vec2};
use std::sync::Arc;

/// A stage of the capture, in the order it happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Login,
    SessionKey,
    Section(Section),
    /// Only on the board when the player asked for the pull history.
    Pulls,
    Export,
}

impl Stop {
    pub const ALL: [Self; 7] = [
        Self::Login,
        Self::SessionKey,
        Self::Section(Section::Discs),
        Self::Section(Section::Agents),
        Self::Section(Section::Wengines),
        Self::Pulls,
        Self::Export,
    ];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|stop| *stop == self)
            .expect("every board stop must appear in Stop::ALL")
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Login => "Login",
            Self::SessionKey => "Session key",
            Self::Section(section) => section.plural(),
            Self::Pulls => "Pull history",
            Self::Export => "Export",
        }
    }

    /// Whether the stage collects things to count, set in the large type.
    fn counts(self) -> bool {
        matches!(self, Self::Section(_) | Self::Pulls)
    }

    /// The words after the count.
    fn counted(self) -> &'static str {
        match self {
            Self::Pulls => "Pulls",
            _ => self.name(),
        }
    }
}

/// Where a stage stands. Each state has its own drawn mark and its own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Arrived,
    /// The stage the capture is waiting on right now.
    Now,
    /// The stage to prepare for before a capture starts.
    Next,
    Waiting,
    /// The run ended without this stage; the export was still saved.
    Missing,
    Failed,
}

impl Mark {
    fn icon(self) -> (Icon, Color32) {
        match self {
            Self::Arrived => (Icon::CircleCheck, SUCCESS),
            Self::Now => (Icon::CircleDot, HEADING),
            Self::Next => (Icon::Circle, TEXT),
            Self::Waiting => (Icon::Circle, MUTED),
            Self::Missing => (Icon::TriangleAlert, WARNING),
            Self::Failed => (Icon::CircleX, ERROR),
        }
    }

    pub fn paint(self, painter: &egui::Painter, center: egui::Pos2) {
        let (icon, color) = self.icon();
        icon.paint(painter, center, 16.0, color);
    }
}

/// What arrived with a stage, or how to collect it if it is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    Ranks(RarityCounts),
    Text(String),
}

impl Detail {
    /// The parts of the text, each with its colour. A rank nobody holds shows
    /// a dash, not a zero.
    fn parts(&self) -> Vec<(String, Color32)> {
        match self {
            Self::Text(text) => vec![(text.clone(), MUTED)],
            Self::Ranks(counts) => [
                ("S", counts.s, RANK_S),
                ("   A", counts.a, RANK_A),
                ("   B", counts.b, RANK_B),
            ]
            .into_iter()
            .flat_map(|(letter, count, color)| {
                let count = match count {
                    0 => " –".to_owned(),
                    count => format!(" {}", grouped(count)),
                };
                [(letter.to_owned(), color), (count, MUTED)]
            })
            .collect(),
        }
    }

    fn text(&self) -> String {
        self.parts().into_iter().map(|(text, _)| text).collect()
    }
}

pub struct Row {
    pub stop: Stop,
    pub mark: Mark,
    pub status: &'static str,
    pub(super) arrival: Option<super::Arrival>,
    pub count: Option<usize>,
    pub detail: Option<Detail>,
}

impl Row {
    fn glow(&self, now: f64) -> f32 {
        let Some(since) = self.arrival.and_then(|arrival| arrival.lit) else {
            return 0.0;
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a clamped 0..=1 animation fraction; f32 precision is plenty"
        )]
        let progress = ((now - since) / SETTLE_SECONDS).clamp(0.0, 1.0) as f32;
        (1.0 - progress).powi(3)
    }

    /// The row as one sentence, for screen readers and hover.
    fn spoken(&self) -> String {
        let mut text = format!("{}: {}", self.stop.name(), self.status);
        if let Some(arrival) = self.arrival {
            text.push_str(&format!(" {}", arrival.at.format("%H:%M")));
        }
        if let Some(count) = self.count {
            text.push_str(&format!(", {}", grouped(count)));
        }
        if let Some(detail) = &self.detail {
            text.push_str(&format!(". {}", detail.text()));
        }
        text
    }
}

/// "1,284": counts read at a glance on the board.
pub fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Text whose digits each sit in a cell of one width, so figures that tick or
/// stack keep their columns. egui cannot ask a font for tabular figures.
pub struct Figures {
    glyphs: Vec<(Arc<egui::Galley>, f32)>,
    pub size: egui::Vec2,
}

impl Figures {
    pub fn new(painter: &egui::Painter, text: &str, font: FontId, color: Color32) -> Self {
        let glyph = |character: char| painter.layout_no_wrap(character.into(), font.clone(), color);
        let cell = ('0'..='9')
            .map(|digit| glyph(digit).size().x)
            .fold(0.0, f32::max);
        let mut size = egui::Vec2::ZERO;
        let glyphs = text
            .chars()
            .map(|character| {
                let galley = glyph(character);
                let advance = if character.is_ascii_digit() {
                    cell
                } else {
                    galley.size().x
                };
                size.x += advance;
                size.y = size.y.max(galley.size().y);
                (galley, advance)
            })
            .collect();
        Self { glyphs, size }
    }

    /// Paint with the left edge at `left` and the text centred on `center_y`.
    pub fn paint(&self, painter: &egui::Painter, left: f32, center_y: f32) {
        let mut x = left;
        for (galley, advance) in &self.glyphs {
            let origin = pos2(
                x + (advance - galley.size().x) * 0.5,
                center_y - galley.size().y * 0.5,
            );
            painter.galley(origin, galley.clone(), Color32::PLACEHOLDER);
            x += advance;
        }
    }
}

/// How the board is set at the two window widths.
#[derive(Clone, Copy)]
pub struct Metrics {
    step_height: f32,
    section_height: f32,
    /// The size of a section's line.
    display: f32,
    /// The details start here, in one column.
    detail_left: f32,
    detail_size: f32,
}

impl Metrics {
    pub const WIDE: Self = Self {
        step_height: 36.0,
        section_height: 50.0,
        display: 30.0,
        detail_left: 208.0,
        detail_size: 14.0,
    };
    pub const COMPACT: Self = Self {
        step_height: 30.0,
        section_height: 42.0,
        display: 26.0,
        detail_left: 140.0,
        detail_size: 13.0,
    };
}

/// The mark, the words and the time at the right edge of a row.
const STATUS_WIDTH: f32 = 130.0;
/// How long an arriving row stays lit.
const SETTLE_SECONDS: f64 = 0.9;

/// Draw the board. A fresh arrival is lit briefly and settles.
pub fn show(ui: &mut egui::Ui, rows: &[Row], metrics: Metrics) {
    let width = ui.available_width();
    ui.spacing_mut().item_spacing.y = 0.0;
    let now = ui.input(|input| input.time);
    for row in rows {
        let height = if row.stop.counts() {
            metrics.section_height
        } else {
            metrics.step_height
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
        let spoken = row.spoken();
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, spoken.as_str()));
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let glow = row.glow(now);
        if glow > 0.0 {
            ui.ctx().request_repaint();
            ui.painter()
                .rect_filled(rect, 0.0, ACCENT.gamma_multiply(glow));
        }
        let rule = Stroke::new(1.0, BORDER);
        ui.painter().hline(rect.x_range(), rect.top(), rule);
        if row.stop == Stop::Export {
            ui.painter().hline(rect.x_range(), rect.bottom(), rule);
        }
        let truncated = paint_row(ui.painter(), rect, row, metrics);
        if truncated && let Some(detail) = &row.detail {
            response.on_hover_text(detail.text());
        }
    }
}

/// Paint one row; returns whether its detail text had to be cut short.
fn paint_row(painter: &egui::Painter, rect: Rect, row: &Row, metrics: Metrics) -> bool {
    let center_y = rect.center().y;
    let place = |x: f32, galley: Arc<egui::Galley>| {
        let origin = pos2(x, center_y - galley.size().y * 0.5);
        painter.galley(origin, galley, TEXT);
    };
    let line = |parts: Vec<(String, Color32)>, font: FontId| {
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        for (text, color) in parts {
            job.append(&text, 0.0, egui::TextFormat::simple(font.clone(), color));
        }
        job
    };

    let name = row.stop.name().to_owned();
    let name = match row.count {
        // What is known is bright, and the words around it are quiet.
        Some(count) => line(
            vec![
                (grouped(count), HEADING),
                (format!(" {}", row.stop.counted()), MUTED),
            ],
            display_font(metrics.display),
        ),
        None if row.stop.counts() => line(vec![(name, MUTED)], display_font(metrics.display)),
        None if row.mark == Mark::Waiting => line(vec![(name, MUTED)], medium_font(15.0)),
        None => line(vec![(name, HEADING)], semibold_font(15.0)),
    };
    let name = painter.layout_job(name);
    let name_width = name.size().x;
    place(rect.left(), name);

    let status_left = rect.right() - STATUS_WIDTH;
    let mut truncated = false;
    if let Some(detail) = &row.detail {
        let left = rect.left() + metrics.detail_left.max(name_width + 14.0);
        let room = status_left - 14.0 - left;
        if room >= 48.0 {
            let mut job = line(detail.parts(), text_font(metrics.detail_size));
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let galley = painter.layout_job(job);
            truncated = galley.elided;
            place(left, galley);
        } else {
            truncated = true;
        }
    }

    row.mark.paint(painter, pos2(status_left + 8.0, center_y));
    let color = match row.mark {
        Mark::Now => HEADING,
        Mark::Waiting => MUTED,
        _ => TEXT,
    };
    let status = line(vec![(row.status.to_owned(), color)], text_font(14.0));
    place(status_left + 23.0, painter.layout_job(status));
    if let Some(arrival) = row.arrival {
        let time = arrival.at.format("%H:%M").to_string();
        let time = Figures::new(painter, &time, text_font(14.0), MUTED);
        time.paint(painter, rect.right() - time.size.x, center_y);
    }
    truncated
}

/// A short label set in fixed-cell figures. Assistive technology reads it as
/// "`name`: `text`".
pub fn figures_label(
    ui: &mut egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    name: &str,
) -> egui::Response {
    let figures = Figures::new(ui.painter(), text, font, color);
    let (rect, response) = ui.allocate_exact_size(figures.size, egui::Sense::hover());
    figures.paint(ui.painter(), rect.left(), rect.center().y);
    let spoken = format!("{name}: {text}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, spoken.as_str()));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_in_thousands() {
        let shown: Vec<_> = [0, 7, 912, 1_284, 20_000, 1_234_567]
            .into_iter()
            .map(grouped)
            .collect();
        assert_eq!(shown, ["0", "7", "912", "1,284", "20,000", "1,234,567"]);
    }

    #[test]
    fn stops_are_listed_in_capture_order() {
        let expected = [
            Stop::Login,
            Stop::SessionKey,
            Stop::Section(Section::Discs),
            Stop::Section(Section::Agents),
            Stop::Section(Section::Wengines),
            Stop::Pulls,
            Stop::Export,
        ];
        assert_eq!(Stop::ALL, expected);
        assert_eq!(expected.map(Stop::index), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(Stop::Section(Section::Wengines).name(), "W-Engines");
    }

    #[test]
    fn only_a_fresh_arrival_glows() {
        let mut row = Row {
            stop: Stop::Login,
            mark: Mark::Arrived,
            status: "Arrived",
            arrival: Some(crate::gui::Arrival {
                at: chrono::Local::now(),
                lit: Some(0.0),
            }),
            count: None,
            detail: None,
        };
        assert_eq!(row.glow(0.0), 1.0);
        assert_eq!(row.glow(SETTLE_SECONDS / 2.0), 0.125);
        assert_eq!(row.glow(SETTLE_SECONDS), 0.0);
        row.arrival.as_mut().unwrap().lit = None;
        assert_eq!(row.glow(0.0), 0.0);
    }

    #[test]
    fn a_row_reads_as_one_sentence() {
        let row = Row {
            stop: Stop::Section(Section::Discs),
            mark: Mark::Arrived,
            status: "Arrived",
            arrival: None,
            count: Some(1284),
            detail: Some(Detail::Ranks(RarityCounts {
                s: 1412,
                a: 380,
                b: 0,
            })),
        };
        // A rank nobody holds shows a dash.
        assert_eq!(
            row.spoken(),
            "Drive Discs: Arrived, 1,284. S 1,412   A 380   B –"
        );
    }
}
