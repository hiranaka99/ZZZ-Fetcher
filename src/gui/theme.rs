//! The departure-board palette, Windows fonts and text styles shared by every view.
use eframe::egui::{self, Color32, FontFamily, FontId, RichText};
use std::path::PathBuf;
use std::sync::Arc;

/// Header and setup rail.
pub const RAIL: Color32 = Color32::from_rgb(22, 24, 28);
/// The work area behind the log.
pub const GROUND: Color32 = Color32::from_rgb(11, 12, 14);
/// The board plate, the darkest surface in the window.
pub const BOARD: Color32 = Color32::from_rgb(5, 5, 6);
pub const FIELD: Color32 = Color32::from_rgb(15, 16, 19);
pub const RULE: Color32 = Color32::from_rgb(42, 45, 51);
/// The hairline between board rows.
pub const ROW_RULE: Color32 = Color32::from_rgb(27, 29, 33);
pub const TEXT: Color32 = Color32::from_rgb(233, 230, 223);
pub const MUTED: Color32 = Color32::from_rgb(155, 151, 142);
/// Live figures only: the clock, times, counts and the current row.
pub const AMBER: Color32 = Color32::from_rgb(255, 176, 0);
pub const SUCCESS: Color32 = Color32::from_rgb(61, 220, 132);
pub const ERROR: Color32 = Color32::from_rgb(255, 98, 89);
/// Notes and warnings in prose; paler than the live amber.
pub const WARNING: Color32 = Color32::from_rgb(255, 203, 107);
/// The service's own line colour: the start action, selection and focus.
pub const LINE: Color32 = Color32::from_rgb(43, 110, 224);
const LINE_HOVER: Color32 = Color32::from_rgb(64, 128, 238);
const LINE_PRESSED: Color32 = Color32::from_rgb(33, 91, 190);
const ON_LINE: Color32 = Color32::from_rgb(246, 248, 255);
/// Line colours of the three inventory sections.
pub const LINE_DISCS: Color32 = Color32::from_rgb(160, 112, 240);
pub const LINE_AGENTS: Color32 = Color32::from_rgb(39, 181, 196);
pub const LINE_WENGINES: Color32 = Color32::from_rgb(226, 88, 154);

const BUTTON: Color32 = Color32::from_rgb(28, 31, 36);
const BUTTON_HOVER: Color32 = Color32::from_rgb(38, 42, 49);
const BORDER: Color32 = Color32::from_rgb(58, 62, 70);
const HOVER_BORDER: Color32 = Color32::from_rgb(118, 124, 136);

pub const LOG_FONT_SIZE: f32 = 13.0;
pub const CORNER: u8 = 3;

const BOARD_FAMILY: &str = "Board";
const LABEL_FAMILY: &str = "Board Semibold";
const TITLE_FAMILY: &str = "Board Bold";
const CAPS_FAMILY: &str = "Board Condensed";

fn named(family: &str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(family.into()))
}

/// Board rows: Bahnschrift at its regular weight.
pub fn board_font(size: f32) -> FontId {
    named(BOARD_FAMILY, size)
}

/// Headings, field labels and buttons.
pub fn label_font(size: f32) -> FontId {
    named(LABEL_FAMILY, size)
}

/// The product name and the clock.
pub fn title_font(size: f32) -> FontId {
    named(TITLE_FAMILY, size)
}

/// Small capital headings, set condensed and tracked out.
pub fn caps(text: &str) -> RichText {
    RichText::new(text.to_uppercase())
        .font(named(CAPS_FAMILY, 12.0))
        .extra_letter_spacing(1.4)
        .color(MUTED)
}

/// A button's label. egui draws button text in the body face unless the
/// label names its own font, so every button asks for the board face here.
pub fn action(text: &str) -> RichText {
    RichText::new(text).font(label_font(14.0))
}

pub fn field_label(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(label_font(13.0))
        .extra_letter_spacing(0.3)
}

/// Height of the row a field label sits in.
const LABEL_ROW: f32 = 18.0;

/// A field label in a row of fixed height, so fields in neighbouring columns
/// stay level whatever shares the row. `trailing` fills the space to the
/// right of the label, from the right edge inward.
pub fn label_row(ui: &mut egui::Ui, text: &str, trailing: impl FnOnce(&mut egui::Ui)) -> egui::Id {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), LABEL_ROW),
        egui::Sense::hover(),
    );
    let side = |rect: egui::Rect, layout: egui::Layout| {
        egui::UiBuilder::new().max_rect(rect).layout(layout)
    };
    let label = ui
        .new_child(side(rect, egui::Layout::left_to_right(egui::Align::Center)))
        .label(field_label(text));
    let rest = rect.with_min_x(label.rect.right() + 12.0);
    trailing(&mut ui.new_child(side(rest, egui::Layout::right_to_left(egui::Align::Center))));
    label.id
}

pub fn helper_text(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(13.0)
        .line_height(Some(18.0))
        .extra_letter_spacing(0.08)
        .color(MUTED)
}

pub fn body_text(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(14.0)
        .line_height(Some(20.0))
        .extra_letter_spacing(0.08)
}

/// Run `add` with buttons drawn in the line colour: the one start action.
pub fn primary<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.override_text_color = Some(ON_LINE);
        for (widget, fill) in [
            (&mut visuals.widgets.inactive, LINE),
            (&mut visuals.widgets.hovered, LINE_HOVER),
            (&mut visuals.widgets.active, LINE_PRESSED),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_fill = fill;
            widget.fg_stroke.color = ON_LINE;
        }
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, LINE);
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ON_LINE);
        visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, ON_LINE);
        add(ui)
    })
    .inner
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.global_style_mut(|style| {
        for (text_style, font) in [
            (egui::TextStyle::Body, FontId::proportional(14.0)),
            // Combo boxes and collapsing headers; buttons use `action`.
            (egui::TextStyle::Button, FontId::proportional(14.0)),
            (egui::TextStyle::Small, FontId::proportional(13.0)),
            (egui::TextStyle::Heading, label_font(18.0)),
            (egui::TextStyle::Monospace, FontId::monospace(LOG_FONT_SIZE)),
        ] {
            style.text_styles.insert(text_style, font);
        }
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(11.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.icon_width = 16.0;
        style.spacing.icon_width_inner = 9.0;
        style.spacing.icon_spacing = 7.0;
        style.visuals = visuals();
    });
}

/// Bahnschrift, Segoe UI and Consolas from the Windows font folder, ahead of
/// egui's bundled fonts, which remain as fallback coverage for missing glyphs.
fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let folder = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Fonts");
    let read = |file: &str| std::fs::read(folder.join(file)).ok();
    let mut install = |name: &str, data: Option<egui::FontData>, family: &mut Vec<String>| {
        if let Some(data) = data {
            fonts.font_data.insert(name.into(), Arc::new(data));
            family.insert(0, name.into());
        }
    };
    let plain = |file: &str| read(file).map(egui::FontData::from_owned);
    let mut proportional = fonts.families[&FontFamily::Proportional].clone();
    let mut monospace = fonts.families[&FontFamily::Monospace].clone();
    install("Windows UI", plain("segoeui.ttf"), &mut proportional);
    install("Windows log", plain("consola.ttf"), &mut monospace);
    // Without Bahnschrift the board falls back to Segoe UI, semibold where the
    // role asks for weight. egui's `strong` only changes emphasis colour.
    let mut semibold = proportional.clone();
    install("Windows UI Semibold", plain("seguisb.ttf"), &mut semibold);

    // Bahnschrift is one variable font; each role is an instance of it. Its
    // line gap sits wholly under the baseline, so half of it (a tenth of the
    // size) is moved above: text then centres in rows and buttons.
    let bahnschrift = read("bahnschrift.ttf");
    let instance = |weight: f32, width: f32| {
        bahnschrift.clone().map(|bytes| {
            egui::FontData::from_owned(bytes).tweak(egui::FontTweak {
                coords: egui::epaint::text::VariationCoords::new([
                    (b"wght", weight),
                    (b"wdth", width),
                ]),
                y_offset_factor: 0.1,
                ..Default::default()
            })
        })
    };
    let mut families = vec![
        (FontFamily::Proportional, proportional.clone()),
        (FontFamily::Monospace, monospace),
    ];
    for (family, weight, width, fallback) in [
        (BOARD_FAMILY, 400.0, 100.0, &proportional),
        (LABEL_FAMILY, 600.0, 100.0, &semibold),
        (TITLE_FAMILY, 700.0, 100.0, &semibold),
        (CAPS_FAMILY, 600.0, 87.5, &semibold),
    ] {
        let mut chain = fallback.clone();
        install(family, instance(weight, width), &mut chain);
        families.push((FontFamily::Name(family.into()), chain));
    }
    fonts.families.extend(families);
    fonts
}

fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = RAIL;
    visuals.window_fill = RAIL;
    visuals.faint_bg_color = RAIL;
    visuals.extreme_bg_color = FIELD;
    visuals.text_edit_bg_color = Some(FIELD);
    visuals.code.bg_color = GROUND;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.hyperlink_color = Color32::from_rgb(132, 176, 255);
    visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = egui::CornerRadius::same(CORNER + 1);
    visuals.menu_corner_radius = egui::CornerRadius::same(CORNER + 1);
    visuals.selection.bg_fill = LINE;
    visuals.selection.stroke = egui::Stroke::new(1.0, ON_LINE);
    visuals.text_cursor.stroke = egui::Stroke::new(1.5, TEXT);
    visuals.collapsing_header_frame = true;
    visuals.disabled_alpha = 0.55;
    let widgets = &mut visuals.widgets;
    for (widget, fill, border) in [
        (&mut widgets.noninteractive, RAIL, RULE),
        (&mut widgets.inactive, BUTTON, BORDER),
        (&mut widgets.hovered, BUTTON_HOVER, HOVER_BORDER),
        (
            &mut widgets.active,
            Color32::from_rgb(26, 50, 96),
            Color32::from_rgb(132, 176, 255),
        ),
        (&mut widgets.open, BUTTON_HOVER, HOVER_BORDER),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = egui::Stroke::new(1.0, border);
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
        widget.corner_radius = egui::CornerRadius::same(CORNER);
        widget.expansion = 0.0;
    }
    // Checkbox and slider wells read as controls, not as holes in the rail.
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(52, 56, 64);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(66, 71, 81);
    visuals
}
