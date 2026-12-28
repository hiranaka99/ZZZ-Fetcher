//! The controls of Zenless Companion's kit that egui does not have as such.
use super::theme::{
    self, BACKGROUND, BORDER, CARD, CARD_CORNER, CORNER, ERROR, HEADING, INPUT, MUTED, ON_PRIMARY,
    PRIMARY, TEXT, WARNING, action, body_text, field_label, helper_text, icon_font, medium_font,
    semibold_font,
};
use eframe::egui::{self, Color32, Rect, Stroke, vec2};

/// Icons from Lucide, the set Zenless Companion uses. Each needs its glyph in
/// `resources/fonts/LucideSubset.ttf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Settings,
    FolderOpen,
    Copy,
    ChevronDown,
    Check,
    CircleCheck,
    Circle,
    CircleDot,
    CircleAlert,
    CircleX,
    TriangleAlert,
}

impl Icon {
    fn glyph(self) -> char {
        match self {
            Self::Settings => '\u{e157}',
            Self::FolderOpen => '\u{e246}',
            Self::Copy => '\u{e0a2}',
            Self::ChevronDown => '\u{e071}',
            Self::Check => '\u{e070}',
            Self::CircleCheck => '\u{e225}',
            Self::Circle => '\u{e07a}',
            Self::CircleDot => '\u{e348}',
            Self::CircleAlert => '\u{e07b}',
            Self::CircleX => '\u{e088}',
            Self::TriangleAlert => '\u{e192}',
        }
    }

    pub fn paint(self, painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
        // The capitals beside an icon sit a little below the middle of a line.
        painter.text(
            center + vec2(0.0, 0.75),
            egui::Align2::CENTER_CENTER,
            self.glyph(),
            icon_font(size),
            color,
        );
    }

    /// The icon in front of a button's label. Painted, not written, so that
    /// assistive technology reads only the label.
    fn atom(self) -> egui::Atom<'static> {
        egui::Atom::paint(vec2(16.0, 16.0), move |ui, args| {
            self.paint(
                ui.painter(),
                args.rect.center(),
                16.0,
                args.fallback_text_color,
            );
        })
    }
}

pub fn icon_button(icon: Icon, label: &str) -> egui::Button<'static> {
    egui::Button::new((icon.atom(), action(label)))
}

/// Run `add` with brass buttons: the one main action of a view.
pub fn primary<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        theme::style_primary(ui);
        add(ui)
    })
    .inner
}

/// Run `add` with buttons that have no surface of their own.
pub fn ghost<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        theme::style_ghost(ui);
        add(ui)
    })
    .inner
}

/// An entry of the menu; the open page has the light plate.
pub fn menu_entry(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    open: bool,
) -> egui::Response {
    ghost(ui, |ui| {
        if open {
            let visuals = ui.visuals_mut();
            visuals.override_text_color = Some(ON_PRIMARY);
            for widget in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
            ] {
                widget.weak_bg_fill = TEXT;
                widget.fg_stroke.color = ON_PRIMARY;
            }
        }
        let text = egui::RichText::new(label).size(15.0);
        let button = match icon {
            Some(icon) => egui::Button::new((icon.atom(), text)),
            None => egui::Button::new(text),
        };
        let response = ui.add(button.corner_radius(4).min_size(vec2(0.0, 32.0)));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), open, label)
        });
        response
    })
}

/// A link inside or under a text, underlined so that it never relies on brass.
pub fn link(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Link::new(
        egui::RichText::new(text)
            .font(semibold_font(14.0))
            .color(PRIMARY)
            .underline(),
    ))
}

const SWITCH: egui::Vec2 = vec2(32.0, 18.0);

/// An on/off setting: its name, the switch at the right edge and, below, what
/// it does. The whole first line can be clicked.
pub fn switch_row(ui: &mut egui::Ui, on: &mut bool, label: &str, hint: &str) -> egui::Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let response = switch(ui, on, label, ui.available_width(), semibold_font(15.0));
        ui.add(egui::Label::new(helper_text(hint)).wrap());
        response
    })
    .inner
}

/// A small switch with its name right beside it, for a toolbar.
pub fn switch_inline(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let font = medium_font(14.0);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), TEXT)
        .size()
        .x;
    switch(ui, on, label, text + 10.0 + SWITCH.x, font)
}

fn switch(
    ui: &mut egui::Ui,
    on: &mut bool,
    label: &str,
    width: f32,
    font: egui::FontId,
) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 28.0), egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, label)
    });
    let slide = ui.ctx().animate_bool_with_time(response.id, *on, 0.15);
    let painter = ui.painter();
    let track = Rect::from_center_size(
        egui::pos2(rect.right() - SWITCH.x * 0.5, rect.center().y),
        SWITCH,
    );
    let off = if response.hovered() {
        INPUT
    } else {
        BACKGROUND.lerp_to_gamma(INPUT, 0.8)
    };
    painter.rect_filled(track, SWITCH.y * 0.5, off.lerp_to_gamma(PRIMARY, slide));
    let radius = SWITCH.y * 0.5 - 2.0;
    let travel = track.shrink(radius + 2.0);
    painter.circle_filled(
        egui::pos2(
            egui::lerp(
                track.left() + radius + 2.0..=track.right() - radius - 2.0,
                slide,
            ),
            travel.center().y,
        ),
        radius,
        TEXT.lerp_to_gamma(ON_PRIMARY, slide),
    );
    painter
        .with_clip_rect(rect.with_max_x(track.left() - 6.0))
        .text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            TEXT,
        );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A choice from a short list.
pub fn select<'a>(id: &'a str, width: f32, shown: &'a str) -> egui::ComboBox<'a> {
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .width(width)
        .icon(|ui, rect, _, _| {
            Icon::ChevronDown.paint(ui.painter(), rect.center(), 16.0, MUTED);
        })
}

/// One entry of `select`; the chosen one has a check mark.
pub fn select_entry<T: PartialEq>(ui: &mut egui::Ui, value: &mut T, entry: T, label: &str) {
    let chosen = *value == entry;
    let response = ghost(ui, |ui| {
        let width = ui.available_width();
        let mark = egui::Atom::paint(vec2(16.0, 16.0), move |ui, args| {
            if chosen {
                Icon::Check.paint(ui.painter(), args.rect.center(), 16.0, HEADING);
            }
        });
        let button = egui::Button::new((label, egui::Atom::grow(), mark))
            .corner_radius(4)
            .min_size(vec2(width, 32.0));
        let response = ui.add(button);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), chosen, label)
        });
        response
    });
    if response.clicked() {
        *value = entry;
    }
}

/// How serious a notice is; its icon says so as well as its colour.
#[derive(Clone, Copy)]
pub enum Tone {
    Warning,
    Error,
}

/// One message on a card.
pub fn notice(ui: &mut egui::Ui, tone: Tone, text: impl Into<String>) {
    let (icon, color) = match tone {
        Tone::Warning => (Icon::TriangleAlert, WARNING),
        Tone::Error => (Icon::CircleAlert, ERROR),
    };
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CARD_CORNER)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 22.0), egui::Sense::hover());
                icon.paint(ui.painter(), rect.center(), 18.0, color);
                ui.add(egui::Label::new(body_text(text)).wrap());
            });
        });
}

/// The name of a field above it. Returns the id that labels the field.
pub fn label(ui: &mut egui::Ui, text: &str) -> egui::Id {
    ui.label(field_label(text)).id
}

pub fn rule(ui: &egui::Ui, y: f32) {
    ui.painter()
        .hline(ui.max_rect().x_range(), y, Stroke::new(1.0, BORDER));
}

/// The brass ring around whatever has the keyboard focus. egui itself only
/// gives a focused control the look of a pressed one.
pub fn focus_ring(ctx: &egui::Context) {
    let Some(response) = ctx
        .memory(|memory| memory.focused())
        .and_then(|id| ctx.read_response(id))
    else {
        return;
    };
    let rect = response.interact_rect;
    if rect.is_positive() {
        ctx.layer_painter(response.layer_id).rect_stroke(
            rect,
            CORNER,
            Stroke::new(3.0, PRIMARY.gamma_multiply(0.5)),
            egui::StrokeKind::Outside,
        );
    }
}

/// A one-line text field as high as the buttons beside it.
pub fn text_field(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .margin(egui::Margin::symmetric(12, 6))
        .align(egui::Align2::LEFT_CENTER)
}
