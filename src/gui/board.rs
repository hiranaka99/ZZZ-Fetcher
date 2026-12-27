//! The departure board: one row per capture stage, painted from plain data.
use super::theme::{
    AMBER, ERROR, LINE, LINE_AGENTS, LINE_DISCS, LINE_WENGINES, MUTED, ROW_RULE, SUCCESS, TEXT,
    WARNING, board_font, caps,
};
use crate::inventory::Section;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, pos2, vec2};
use std::sync::Arc;

/// A stage of the capture, in the order it happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Login,
    SessionKey,
    Section(Section),
    Export,
}

impl Stop {
    pub const ALL: [Self; 6] = [
        Self::Login,
        Self::SessionKey,
        Self::Section(Section::Discs),
        Self::Section(Section::Agents),
        Self::Section(Section::Wengines),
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
            Self::Export => "Export",
        }
    }

    /// The colour that identifies this stage, always beside its name.
    fn line(self) -> Color32 {
        match self {
            Self::Login | Self::SessionKey => LINE,
            Self::Section(Section::Discs) => LINE_DISCS,
            Self::Section(Section::Agents) => LINE_AGENTS,
            Self::Section(Section::Wengines) => LINE_WENGINES,
            Self::Export => TEXT,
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
    fn color(self) -> Color32 {
        match self {
            Self::Arrived => SUCCESS,
            Self::Now => AMBER,
            Self::Next => TEXT,
            Self::Waiting => MUTED,
            Self::Missing => WARNING,
            Self::Failed => ERROR,
        }
    }
}

pub struct Row {
    pub stop: Stop,
    pub mark: Mark,
    pub status: &'static str,
    pub(super) arrival: Option<super::Arrival>,
    pub count: Option<usize>,
    /// What to do for this stage, or what arrived with it.
    pub detail: Option<String>,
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

    fn status_text(&self, with_time: bool) -> String {
        match (with_time, self.arrival) {
            (true, Some(arrival)) => format!("{} {}", self.status, arrival.at.format("%H:%M")),
            _ => self.status.to_owned(),
        }
    }

    /// The row as one sentence, for screen readers and hover.
    fn spoken(&self) -> String {
        let mut text = format!("{}: {}", self.stop.name(), self.status_text(true));
        if let Some(count) = self.count {
            text.push_str(&format!(", {}", grouped(count)));
        }
        if let Some(detail) = &self.detail {
            text.push_str(&format!(". {detail}"));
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
    row_height: f32,
    font_size: f32,
    status_width: f32,
    /// Column headings and a Time column, when the width also allows it.
    full: bool,
}

impl Metrics {
    pub const WIDE: Self = Self {
        row_height: 34.0,
        font_size: 19.0,
        status_width: 172.0,
        full: true,
    };
    pub const COMPACT: Self = Self {
        row_height: 25.0,
        font_size: 16.0,
        status_width: 146.0,
        full: false,
    };
}

/// The dash in the Time column of a stage that has not arrived.
const NO_TIME: Color32 = Color32::from_rgb(64, 68, 76);
const TIME_WIDTH: f32 = 76.0;
const COUNT_WIDTH: f32 = 84.0;
const COLUMN_GAP: f32 = 20.0;
/// The stage column keeps at least this much before the Time column appears.
const STAGE_MIN_WIDTH: f32 = 330.0;
/// How long an arriving row stays lit.
const SETTLE_SECONDS: f64 = 0.9;
/// Amber over a row the moment it arrives, as a share of full strength.
const ARRIVAL_WASH: f32 = 0.22;

struct Columns {
    time: Option<f32>,
    stage: f32,
    count_right: f32,
    status: f32,
}

impl Columns {
    fn new(rect: Rect, metrics: Metrics) -> Self {
        let status = rect.right() - metrics.status_width;
        let count_right = status - COLUMN_GAP;
        let stage_width = count_right - COUNT_WIDTH - rect.left();
        let time =
            (metrics.full && stage_width - TIME_WIDTH >= STAGE_MIN_WIDTH).then_some(rect.left());
        Self {
            time,
            stage: rect.left() + if time.is_some() { TIME_WIDTH } else { 0.0 },
            count_right,
            status,
        }
    }
}

/// Draw the board. A fresh arrival glows briefly and settles.
pub fn show(ui: &mut egui::Ui, rows: &[Row; Stop::ALL.len()], metrics: Metrics) {
    let width = ui.available_width();
    ui.spacing_mut().item_spacing.y = 0.0;
    let outer = Rect::from_min_size(ui.cursor().min, vec2(width, 0.0));
    let columns = Columns::new(outer, metrics);
    if metrics.full {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 22.0), egui::Sense::hover());
        let heading = |text: &str, x: f32, align: egui::Align2| {
            let galley = egui::WidgetText::from(caps(text)).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Small,
            );
            let anchor = align.anchor_size(pos2(x, rect.top() + 2.0), galley.size());
            ui.painter().galley(anchor.min, galley, MUTED);
        };
        if let Some(time) = columns.time {
            heading("Time", time, egui::Align2::LEFT_TOP);
        }
        heading("Stage", columns.stage, egui::Align2::LEFT_TOP);
        heading("Count", columns.count_right, egui::Align2::RIGHT_TOP);
        heading("Status", columns.status, egui::Align2::LEFT_TOP);
    }
    let now = ui.input(|input| input.time);
    for row in rows {
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, metrics.row_height), egui::Sense::hover());
        let spoken = row.spoken();
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, spoken.as_str()));
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let glow = row.glow(now);
        // The only amber field on the plate: a row the moment it arrives.
        if glow > 0.0 {
            ui.ctx().request_repaint();
            ui.painter()
                .rect_filled(rect, 0.0, AMBER.gamma_multiply(ARRIVAL_WASH * glow));
        }
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1.0, ROW_RULE));
        let truncated = paint_row(ui, rect, row, &columns, metrics);
        if truncated && let Some(detail) = &row.detail {
            response.on_hover_text(detail);
        }
    }
}

/// Paint one row; returns whether its detail text had to be cut short.
fn paint_row(ui: &egui::Ui, rect: Rect, row: &Row, columns: &Columns, metrics: Metrics) -> bool {
    let painter = ui.painter();
    let font = board_font(metrics.font_size);
    let center_y = rect.center().y;
    let text = |content: &str, font: FontId, color: Color32| {
        painter.layout_no_wrap(content.to_owned(), font, color)
    };
    let left_centered =
        |x: f32, galley: &Arc<egui::Galley>| pos2(x, center_y - galley.size().y * 0.5);

    if let Some(time) = columns.time {
        match row.arrival {
            Some(arrival) => Figures::new(
                painter,
                &arrival.at.format("%H:%M").to_string(),
                font.clone(),
                AMBER,
            )
            .paint(painter, time, center_y),
            None => {
                let color = if row.mark == Mark::Now {
                    AMBER
                } else {
                    NO_TIME
                };
                painter.hline(time..=time + 18.0, center_y, Stroke::new(1.5, color));
            }
        }
    }

    // The line colour, then the stage name, then what to do or what arrived.
    let bar_height = (metrics.font_size * 0.95).round();
    painter.rect_filled(
        Rect::from_center_size(pos2(columns.stage + 2.0, center_y), vec2(4.0, bar_height)),
        1.0,
        row.stop.line(),
    );
    let name_color = if row.mark == Mark::Waiting {
        MUTED
    } else {
        TEXT
    };
    let name = text(row.stop.name(), font.clone(), name_color);
    let name_left = columns.stage + 16.0;
    painter.galley(left_centered(name_left, &name), name.clone(), name_color);

    let count = row
        .count
        .map(|count| Figures::new(painter, &grouped(count), font.clone(), AMBER));
    let count_width = count.as_ref().map_or(0.0, |figures| figures.size.x);
    if let Some(count) = &count {
        count.paint(painter, columns.count_right - count_width, center_y);
    }

    let mut truncated = false;
    if let Some(detail) = &row.detail {
        let detail_left = name_left + name.size().x + 16.0;
        let room = columns.count_right - count_width - 14.0 - detail_left;
        if room >= 48.0 {
            // An instruction is set in the board's own face, close to the
            // stage name's size; what arrived stays a quiet annotation.
            let (detail_font, color) = if row.mark == Mark::Now {
                (board_font((metrics.font_size * 0.84).round()), TEXT)
            } else {
                (FontId::proportional(13.0), MUTED)
            };
            let mut job =
                egui::text::LayoutJob::simple_singleline(detail.clone(), detail_font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let galley = painter.layout_job(job);
            truncated = galley.elided;
            let origin = pos2(detail_left, center_y - galley.size().y * 0.5);
            painter.galley(origin, galley, color);
        } else {
            truncated = true;
        }
    }

    let color = row.mark.color();
    paint_mark(
        painter,
        pos2(columns.status + 7.0, center_y),
        (metrics.font_size * 0.29).round(),
        row.mark,
    );
    let status = text(&row.status_text(columns.time.is_none()), font, color);
    painter.galley(left_centered(columns.status + 24.0, &status), status, color);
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

/// The state as a shape, so it never depends on colour or on a font's symbols.
pub fn paint_mark(painter: &egui::Painter, center: Pos2, radius: f32, mark: Mark) {
    let color = mark.color();
    let outline = Stroke::new(1.6, color);
    match mark {
        Mark::Arrived => {
            painter.circle_filled(center, radius, color);
        }
        Mark::Now => {
            painter.circle_stroke(center, radius - 0.8, outline);
            let half: Vec<Pos2> = (0..=16)
                .map(|step| {
                    let angle =
                        std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (step as f32 / 16.0);
                    center + (radius - 0.8) * vec2(angle.cos(), angle.sin())
                })
                .collect();
            painter.add(egui::Shape::convex_polygon(half, color, Stroke::NONE));
        }
        Mark::Next | Mark::Waiting => {
            painter.circle_stroke(center, radius - 0.8, outline);
        }
        Mark::Missing => {
            painter.circle_stroke(center, radius - 0.8, outline);
            painter.hline(
                center.x - radius * 0.45..=center.x + radius * 0.45,
                center.y,
                outline,
            );
        }
        Mark::Failed => {
            let arm = radius * 0.85;
            let stroke = Stroke::new(2.0, color);
            painter.line_segment([center - vec2(arm, arm), center + vec2(arm, arm)], stroke);
            painter.line_segment([center + vec2(-arm, arm), center + vec2(arm, -arm)], stroke);
        }
    }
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
            Stop::Export,
        ];
        assert_eq!(Stop::ALL, expected);
        assert_eq!(expected.map(Stop::index), [0, 1, 2, 3, 4, 5]);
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
            detail: Some("S 412 · A 380 · B 492".into()),
        };
        assert_eq!(
            row.spoken(),
            "Drive Discs: Arrived, 1,284. S 412 · A 380 · B 492"
        );
    }
}
