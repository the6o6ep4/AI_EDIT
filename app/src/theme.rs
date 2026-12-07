//! Власна темна тема: палітра, шрифти з іконками Phosphor, стилі віджетів.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle};

pub use egui_phosphor::regular as icon;

// Поверхні: від найглибшої до найвищої.
pub const BG: Color32 = Color32::from_rgb(14, 15, 19);
pub const PANEL: Color32 = Color32::from_rgb(21, 22, 28);
pub const CARD: Color32 = Color32::from_rgb(29, 31, 39);
pub const CARD_HI: Color32 = Color32::from_rgb(38, 41, 52);
pub const BORDER: Color32 = Color32::from_rgb(44, 47, 58);
pub const TEXT: Color32 = Color32::from_rgb(226, 229, 236);
pub const TEXT_DIM: Color32 = Color32::from_rgb(138, 144, 160);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(92, 97, 112);

/// Основний акцент (кнопки дії, плейхед, виділення).
pub const ACCENT: Color32 = Color32::from_rgb(255, 106, 61);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(86, 44, 32);
/// Зміни агента.
pub const AGENT: Color32 = Color32::from_rgb(160, 130, 255);
pub const OK: Color32 = Color32::from_rgb(92, 214, 150);
pub const ERR: Color32 = Color32::from_rgb(255, 110, 110);
pub const WARN: Color32 = Color32::from_rgb(255, 200, 80);

// Кольори кліпів.
pub const CLIP_VIDEO: Color32 = Color32::from_rgb(46, 84, 140);
pub const CLIP_AUDIO: Color32 = Color32::from_rgb(28, 110, 96);
pub const CLIP_TEXT: Color32 = Color32::from_rgb(150, 92, 40);

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(16.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.slider_width = 150.0;
    style.spacing.window_margin = Margin::same(14);

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = CARD;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.slider_trailing_fill = true;
    v.override_text_color = None;

    let r = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = CARD;
    w.inactive.weak_bg_fill = CARD;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = CARD_HI;
    w.hovered.weak_bg_fill = CARD_HI;
    w.hovered.bg_stroke = Stroke::new(1.0, BORDER);
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = ACCENT_SOFT;
    w.active.weak_bg_fill = ACCENT_SOFT;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open = w.hovered;

    ctx.set_style_of(egui::Theme::Dark, style);
    ctx.set_theme(egui::Theme::Dark);
}

/// Кнопка-іконка без фону (для панелей інструментів).
pub fn icon_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(glyph).size(17.0)).frame(false).min_size(egui::vec2(28.0, 26.0))).on_hover_text(tip)
}

/// Кнопка-іконка, що лишається підсвіченою, коли `on`.
pub fn toggle_icon(ui: &mut egui::Ui, on: bool, glyph: &str, tip: &str) -> egui::Response {
    let text = egui::RichText::new(glyph).size(17.0).color(if on { ACCENT } else { TEXT_DIM });
    ui.add(egui::Button::new(text).selected(on).min_size(egui::vec2(28.0, 26.0))).on_hover_text(tip)
}

/// Основна акцентна кнопка.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).strong().color(Color32::WHITE))
            .fill(ACCENT)
            .corner_radius(CornerRadius::same(8))
            .min_size(egui::vec2(0.0, 30.0)),
    )
}

/// Картка-секція з заголовком.
pub fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title).small().strong().color(TEXT_DIM));
            ui.add_space(2.0);
            add(ui)
        })
        .inner
}

/// Вкладки-«пігулки»; повертає true, якщо вибір змінився.
pub fn tabs<T: PartialEq + Copy>(ui: &mut egui::Ui, current: &mut T, items: &[(T, &str, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (val, glyph, label) in items {
            let on = *current == *val;
            let text = egui::RichText::new(format!("{glyph} {label}")).color(if on { Color32::WHITE } else { TEXT_DIM });
            let b = egui::Button::new(text).fill(if on { CARD_HI } else { Color32::TRANSPARENT }).corner_radius(CornerRadius::same(8));
            if ui.add(b).clicked() && !on {
                *current = *val;
                changed = true;
            }
        }
    });
    changed
}
