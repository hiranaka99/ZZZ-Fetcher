//! The dark palette, Windows fonts and text styles shared by every view.
use eframe::egui::{self, Color32, FontFamily, FontId, RichText};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

pub const SETTINGS: Color32 = Color32::from_rgb(32, 37, 45);
pub const TEXT: Color32 = Color32::from_rgb(225, 231, 239);
pub const MUTED: Color32 = Color32::from_rgb(166, 178, 194);
pub const FIELD: Color32 = Color32::from_rgb(21, 26, 33);
pub const ACCENT: Color32 = Color32::from_rgb(40, 91, 145);
pub const TERMINAL: Color32 = Color32::from_rgb(17, 21, 27);
pub const ERROR: Color32 = Color32::from_rgb(255, 167, 171);
pub const WARNING: Color32 = Color32::from_rgb(245, 204, 133);
pub const SUCCESS: Color32 = Color32::from_rgb(166, 216, 187);
const BORDER: Color32 = Color32::from_rgb(52, 62, 76);
const HOVER_BORDER: Color32 = Color32::from_rgb(113, 140, 172);

pub const LOG_FONT_SIZE: f32 = 13.0;
const SEMIBOLD_FAMILY: &str = "UI Semibold";

pub fn semibold_font(size: f32) -> FontId {
    static FAMILY: LazyLock<FontFamily> =
        LazyLock::new(|| FontFamily::Name(SEMIBOLD_FAMILY.into()));
    FontId::new(size, FAMILY.clone())
}

pub fn field_label(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(semibold_font(13.0))
        .extra_letter_spacing(0.1)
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

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.global_style_mut(|style| {
        for (text_style, font) in [
            (egui::TextStyle::Body, FontId::proportional(14.0)),
            (egui::TextStyle::Button, semibold_font(14.0)),
            (egui::TextStyle::Small, FontId::proportional(13.0)),
            (egui::TextStyle::Heading, semibold_font(18.0)),
            (egui::TextStyle::Monospace, FontId::monospace(LOG_FONT_SIZE)),
        ] {
            style.text_styles.insert(text_style, font);
        }
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.visuals = visuals();
    });
}

/// Segoe UI and Consolas from the Windows font folder, ahead of egui's bundled
/// fonts, which remain as fallback coverage for missing glyphs.
fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let folder = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Fonts");
    let mut install = |name: &str, file: &str, family: &mut Vec<String>| {
        if let Ok(bytes) = std::fs::read(folder.join(file)) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            family.insert(0, name.into());
        }
    };
    let mut proportional = fonts.families[&FontFamily::Proportional].clone();
    let mut monospace = fonts.families[&FontFamily::Monospace].clone();
    install("Windows UI", "segoeui.ttf", &mut proportional);
    install("Windows log", "consola.ttf", &mut monospace);
    // A separate family selects the real weight; egui's `strong` only changes
    // emphasis color.
    let mut semibold = proportional.clone();
    install(SEMIBOLD_FAMILY, "seguisb.ttf", &mut semibold);
    fonts.families.extend([
        (FontFamily::Proportional, proportional),
        (FontFamily::Monospace, monospace),
        (FontFamily::Name(SEMIBOLD_FAMILY.into()), semibold),
    ]);
    fonts
}

fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = SETTINGS;
    visuals.window_fill = FIELD;
    visuals.faint_bg_color = SETTINGS;
    visuals.extreme_bg_color = FIELD;
    visuals.text_edit_bg_color = Some(FIELD);
    visuals.code_bg_color = TERMINAL;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.hyperlink_color = Color32::from_rgb(147, 184, 226);
    visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = egui::Stroke::new(1.0, TEXT);
    visuals.text_cursor.stroke = egui::Stroke::new(1.5, TEXT);
    visuals.collapsing_header_frame = true;
    visuals.disabled_alpha = 0.8;
    let widgets = &mut visuals.widgets;
    for (widget, fill, border) in [
        (&mut widgets.noninteractive, SETTINGS, BORDER),
        (
            &mut widgets.inactive,
            Color32::from_rgb(72, 84, 101),
            Color32::from_rgb(66, 79, 97),
        ),
        (
            &mut widgets.hovered,
            Color32::from_rgb(41, 53, 68),
            HOVER_BORDER,
        ),
        (
            &mut widgets.active,
            ACCENT,
            Color32::from_rgb(130, 167, 208),
        ),
        (
            &mut widgets.open,
            Color32::from_rgb(38, 55, 71),
            HOVER_BORDER,
        ),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = egui::Stroke::new(1.0, border);
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT);
        widget.corner_radius = egui::CornerRadius::same(4);
        widget.expansion = 0.0;
    }
    visuals.widgets.inactive.weak_bg_fill = FIELD;
    visuals
}
