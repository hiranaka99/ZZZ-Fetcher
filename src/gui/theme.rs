//! Zenless Companion's colours, typefaces and text styles, shared by every
//! view. The values match `apps/zzz-frontend/src/styles.css` in that project.
use eframe::egui::{self, Color32, FontFamily, FontId, RichText};
use std::path::PathBuf;
use std::sync::Arc;

pub const BACKGROUND: Color32 = Color32::from_rgb(20, 16, 18);
/// A surface that groups something, such as a notice.
pub const CARD: Color32 = Color32::from_rgb(32, 23, 27);
/// What floats: menus and tooltips.
const POPOVER: Color32 = Color32::from_rgb(42, 32, 37);
/// The band at the end of the window, which holds the log.
pub const STRIP: Color32 = Color32::from_rgb(16, 12, 14);
/// Under the pointer, and over a row the moment it arrives.
pub const ACCENT: Color32 = Color32::from_rgb(53, 40, 46);
/// The thin rules between rows and sections.
pub const BORDER: Color32 = Color32::from_rgb(69, 54, 61);
/// The outline of a control.
pub const INPUT: Color32 = Color32::from_rgb(123, 102, 112);
pub const HEADING: Color32 = Color32::from_rgb(245, 236, 229);
pub const TEXT: Color32 = Color32::from_rgb(234, 223, 216);
pub const MUTED: Color32 = Color32::from_rgb(191, 175, 172);
/// Brass: actions, links and focus, never a state.
pub const PRIMARY: Color32 = Color32::from_rgb(195, 154, 107);
const PRIMARY_HOVER: Color32 = Color32::from_rgb(178, 140, 98);
const PRIMARY_PRESSED: Color32 = Color32::from_rgb(160, 126, 89);
pub const ON_PRIMARY: Color32 = Color32::from_rgb(28, 19, 23);
pub const SUCCESS: Color32 = Color32::from_rgb(156, 181, 138);
pub const ERROR: Color32 = Color32::from_rgb(217, 120, 108);
/// Also the colour of S-Rank, as in Zenless Companion.
pub const WARNING: Color32 = Color32::from_rgb(224, 164, 87);
pub const RANK_S: Color32 = WARNING;
pub const RANK_A: Color32 = Color32::from_rgb(192, 138, 208);
pub const RANK_B: Color32 = Color32::from_rgb(127, 176, 210);

/// `INPUT` at 30% and 50% over the background, as the outline button has it.
const CONTROL: Color32 = Color32::from_rgb(51, 42, 46);
const CONTROL_HOVER: Color32 = Color32::from_rgb(72, 59, 65);
/// Selected text keeps its light colour, so brass itself would be too bright.
const SELECTION: Color32 = Color32::from_rgb(107, 82, 56);

pub const LOG_FONT_SIZE: f32 = 13.0;
/// Fields and buttons.
pub const CONTROL_HEIGHT: f32 = 36.0;
pub const CORNER: u8 = 6;
pub const CARD_CORNER: u8 = 8;

const DISPLAY_FAMILY: &str = "Display";
const MEDIUM_FAMILY: &str = "Text Medium";
const SEMIBOLD_FAMILY: &str = "Text Semibold";
const BOLD_FAMILY: &str = "Text Bold";
const ICON_FAMILY: &str = "Icons";

fn named(family: &str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(family.into()))
}

/// League Gothic: headings, names and the few numbers a view is about. Not
/// below 24, and never for labels, buttons or running text.
pub fn display_font(size: f32) -> FontId {
    named(DISPLAY_FAMILY, size)
}

pub fn text_font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn medium_font(size: f32) -> FontId {
    named(MEDIUM_FAMILY, size)
}

pub fn semibold_font(size: f32) -> FontId {
    named(SEMIBOLD_FAMILY, size)
}

/// The product name.
pub fn bold_font(size: f32) -> FontId {
    named(BOLD_FAMILY, size)
}

pub fn icon_font(size: f32) -> FontId {
    named(ICON_FAMILY, size)
}

pub fn display(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(display_font(size)).color(HEADING)
}

/// A button's label. egui draws button text in the body face unless the
/// label names its own font.
pub fn action(text: &str) -> RichText {
    RichText::new(text).font(medium_font(14.0))
}

pub fn field_label(text: impl Into<String>) -> RichText {
    RichText::new(text).font(semibold_font(14.0))
}

pub fn helper_text(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(14.0)
        .line_height(Some(20.0))
        .color(MUTED)
}

pub fn body_text(text: impl Into<String>) -> RichText {
    RichText::new(text).size(15.0).line_height(Some(22.0))
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.global_style_mut(|style| {
        for (text_style, font) in [
            (egui::TextStyle::Body, text_font(15.0)),
            // Combo boxes and number fields; buttons use `action`.
            (egui::TextStyle::Button, text_font(14.0)),
            (egui::TextStyle::Small, text_font(13.0)),
            (egui::TextStyle::Heading, display_font(28.0)),
            (egui::TextStyle::Monospace, FontId::monospace(LOG_FONT_SIZE)),
        ] {
            style.text_styles.insert(text_style, font);
        }
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = CONTROL_HEIGHT;
        style.spacing.icon_width = 16.0;
        style.spacing.menu_margin = egui::Margin::same(4);
        style.visuals = visuals();
    });
}

/// League Gothic, Libre Franklin and the icons are part of the app. Consolas
/// for the log and Segoe UI for glyphs that Libre Franklin lacks come from the
/// Windows font folder, ahead of egui's own fonts as the last resort.
fn fonts() -> egui::FontDefinitions {
    const LEAGUE_GOTHIC: &[u8] = include_bytes!("../../resources/fonts/LeagueGothic.ttf");
    const LIBRE_FRANKLIN: &[u8] = include_bytes!("../../resources/fonts/LibreFranklin.ttf");
    const LUCIDE: &[u8] = include_bytes!("../../resources/fonts/LucideSubset.ttf");

    let mut fonts = egui::FontDefinitions::default();
    let folder = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Fonts");
    let mut install = |name: &str, data: egui::FontData, family: &mut Vec<String>| {
        fonts.font_data.insert(name.into(), Arc::new(data));
        family.insert(0, name.into());
    };
    let mut fallback = fonts.families[&FontFamily::Proportional].clone();
    let mut monospace = fonts.families[&FontFamily::Monospace].clone();
    for (name, file, family) in [
        ("Windows UI", "segoeui.ttf", &mut fallback),
        ("Windows log", "consola.ttf", &mut monospace),
    ] {
        if let Ok(bytes) = std::fs::read(folder.join(file)) {
            install(name, egui::FontData::from_owned(bytes), family);
        }
    }
    let mut families = vec![(FontFamily::Monospace, monospace)];
    // One variable font; each weight is an instance of it.
    for (family, weight) in [
        (None, 400.0),
        (Some(MEDIUM_FAMILY), 500.0),
        (Some(SEMIBOLD_FAMILY), 600.0),
        (Some(BOLD_FAMILY), 700.0),
    ] {
        let data = egui::FontData::from_static(LIBRE_FRANKLIN).tweak(egui::FontTweak {
            coords: egui::epaint::text::VariationCoords::new([(b"wght", weight)]),
            ..Default::default()
        });
        let mut chain = fallback.clone();
        install(family.unwrap_or("Text"), data, &mut chain);
        families.push((
            family.map_or(FontFamily::Proportional, |name| {
                FontFamily::Name(name.into())
            }),
            chain,
        ));
    }
    for (family, bytes) in [(DISPLAY_FAMILY, LEAGUE_GOTHIC), (ICON_FAMILY, LUCIDE)] {
        let mut chain = fallback.clone();
        install(family, egui::FontData::from_static(bytes), &mut chain);
        families.push((FontFamily::Name(family.into()), chain));
    }
    fonts.families.extend(families);
    fonts
}

fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = POPOVER;
    visuals.faint_bg_color = CARD;
    visuals.extreme_bg_color = STRIP;
    visuals.text_edit_bg_color = Some(CONTROL);
    visuals.code.bg_color = STRIP;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.hyperlink_color = PRIMARY;
    visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = egui::CornerRadius::same(CORNER);
    visuals.menu_corner_radius = egui::CornerRadius::same(CORNER);
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = egui::Stroke::new(1.0, PRIMARY);
    visuals.text_cursor.stroke = egui::Stroke::new(1.5, HEADING);
    visuals.disabled_alpha = 0.5;
    let widgets = &mut visuals.widgets;
    for (widget, fill, border) in [
        (&mut widgets.noninteractive, BACKGROUND, BORDER),
        (&mut widgets.inactive, CONTROL, INPUT),
        (&mut widgets.hovered, CONTROL_HOVER, INPUT),
        (&mut widgets.active, ACCENT, INPUT),
        (&mut widgets.open, CONTROL_HOVER, INPUT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = egui::Stroke::new(1.0, border);
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
        widget.corner_radius = egui::CornerRadius::same(CORNER);
        widget.expansion = 0.0;
    }
    // Scroll handles are the control colour, a step quieter at rest.
    visuals.widgets.inactive.bg_fill = CONTROL_HOVER;
    visuals.widgets.hovered.bg_fill = INPUT;
    visuals.widgets.active.bg_fill = INPUT;
    visuals
}

/// Draw buttons inside `ui` in brass. A view has one of these at a time.
pub fn style_primary(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(ON_PRIMARY);
    for (widget, fill) in [
        (&mut visuals.widgets.inactive, PRIMARY),
        (&mut visuals.widgets.hovered, PRIMARY_HOVER),
        (&mut visuals.widgets.active, PRIMARY_PRESSED),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = egui::Stroke::NONE;
        widget.fg_stroke.color = ON_PRIMARY;
    }
}

/// Draw buttons inside `ui` without a surface until the pointer is on them.
pub fn style_ghost(ui: &mut egui::Ui) {
    let widgets = &mut ui.visuals_mut().widgets;
    for (widget, fill) in [
        (&mut widgets.inactive, Color32::TRANSPARENT),
        (&mut widgets.hovered, ACCENT),
        (&mut widgets.active, ACCENT),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_stroke = egui::Stroke::NONE;
    }
}
