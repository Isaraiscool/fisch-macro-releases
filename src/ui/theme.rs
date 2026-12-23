// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::style::WidgetVisuals;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, TextStyle, Theme,
    ThemePreference, Vec2, Visuals,
};

/// Whether the light palette is in use. Set by `set_light`; read by every colour below.
static LIGHT: AtomicBool = AtomicBool::new(false);

const fn rgb(v: u8) -> Color32 {
    Color32::from_rgb(v, v, v)
}

fn pick(dark: Color32, light: Color32) -> Color32 {
    if LIGHT.load(Ordering::Relaxed) { light } else { dark }
}

/// The background: black in the dark palette, white in the light one.
pub fn black() -> Color32 {
    pick(rgb(0x00), rgb(0xFF))
}
/// The strongest text and marks: white in the dark palette, black in the light one.
pub fn white() -> Color32 {
    pick(rgb(0xFF), rgb(0x00))
}
/// Borders of controls: at least 3:1 against the background, so a box can be seen.
pub fn outline() -> Color32 {
    pick(rgb(0x6E), rgb(0x8A))
}
/// Thin dividers between sections, which only need to be faint.
pub fn hairline() -> Color32 {
    pick(rgb(0x2A), rgb(0xD4))
}
pub fn hover_outline() -> Color32 {
    pick(rgb(0x8A), rgb(0x80))
}
pub fn text() -> Color32 {
    pick(rgb(0xD6), rgb(0x24))
}
pub fn dim() -> Color32 {
    pick(rgb(0x8A), rgb(0x5E))
}
pub fn hover() -> Color32 {
    pick(rgb(0x14), rgb(0xF0))
}
pub fn active() -> Color32 {
    pick(rgb(0x20), rgb(0xE2))
}
/// Bar preview: the player bar's outline.
pub fn preview_bar() -> Color32 {
    pick(rgb(0x5A), rgb(0x80))
}
/// Bar preview: the landing marker and target zone.
pub fn preview_mark() -> Color32 {
    pick(rgb(0xBD), rgb(0x40))
}

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

/// Switches between the dark and the light palette and restyles the window.
pub fn set_light(ctx: &egui::Context, light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
    let visuals = visuals();
    ctx.style_mut_of(Theme::Dark, |style| style.visuals = visuals);
}

pub const CORNER_RADIUS: u8 = 6;
pub const SMALL: f32 = 12.0;
pub const BODY: f32 = 12.5;
pub const TITLE: f32 = 14.0;
/// Slightly tighter letter spacing for titles, in points.
pub const TITLE_TRACKING: f32 = -0.2;

const ITEM_SPACING: Vec2 = Vec2::new(8.0, 6.0);
const BUTTON_PADDING: Vec2 = Vec2::new(10.0, 4.0);
const REGULAR_FONT: &str = "geist-regular";
const MEDIUM_FONT: &str = "geist-medium";
const MEDIUM_FAMILY: &str = "medium";

/// Geist Regular, for text.
pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Geist Medium, for titles and numbers.
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM_FAMILY.into()))
}

/// Flat fills, 1 px grey outlines, no shadows, the Geist font, in the palette `set_light` chose (dark by default).
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(ThemePreference::Dark);
    let visuals = visuals();
    ctx.style_mut_of(Theme::Dark, |style| {
        style.visuals = visuals;
        style.spacing.item_spacing = ITEM_SPACING;
        style.spacing.button_padding = BUTTON_PADDING;
        // A solid scroll bar keeps its own lane, so rows end before it instead of running under it.
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.interaction.selectable_labels = false;
        // Hints show at once, and also while the mouse still moves over them.
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
        style.text_styles = [
            (TextStyle::Small, regular(SMALL)),
            (TextStyle::Body, regular(BODY)),
            (TextStyle::Button, regular(BODY)),
            (TextStyle::Monospace, FontId::new(BODY - 1.0, FontFamily::Monospace)),
            (TextStyle::Heading, medium(TITLE)),
        ]
        .into();
    });
}

/// Geist Regular leads the proportional family; Geist Medium leads its own family. egui's fonts stay as fallbacks.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let regular = FontData::from_static(include_bytes!("../../assets/fonts/Geist-Regular.ttf"));
    let medium = FontData::from_static(include_bytes!("../../assets/fonts/Geist-Medium.ttf"));
    fonts.font_data.insert(REGULAR_FONT.into(), Arc::new(regular));
    fonts.font_data.insert(MEDIUM_FONT.into(), Arc::new(medium));
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    let mut medium_chain = vec![MEDIUM_FONT.to_string()];
    medium_chain.extend(proportional.iter().cloned());
    proportional.insert(0, REGULAR_FONT.into());
    fonts.families.insert(FontFamily::Name(MEDIUM_FAMILY.into()), medium_chain);
    fonts
}

fn visuals() -> Visuals {
    let mut visuals = if is_light() { Visuals::light() } else { Visuals::dark() };
    visuals.panel_fill = black();
    visuals.window_fill = black();
    visuals.extreme_bg_color = black();
    visuals.faint_bg_color = black();
    visuals.window_stroke = Stroke::new(1.0, outline());
    visuals.window_shadow = Shadow::NONE;
    visuals.popup_shadow = Shadow::NONE;
    visuals.window_corner_radius = CornerRadius::same(CORNER_RADIUS);
    visuals.menu_corner_radius = CornerRadius::same(CORNER_RADIUS);
    visuals.selection.bg_fill = active();
    visuals.selection.stroke = Stroke::new(1.0, white());
    visuals.hyperlink_color = white();
    visuals.warn_fg_color = white();
    visuals.error_fg_color = white();
    let widgets = &mut visuals.widgets;
    for widget in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.open] {
        style_widget(widget, black(), outline());
    }
    style_widget(&mut widgets.hovered, hover(), hover_outline());
    style_widget(&mut widgets.active, active(), text());
    visuals
}

fn style_widget(widget: &mut WidgetVisuals, fill: Color32, outline: Color32) {
    widget.bg_fill = fill;
    widget.weak_bg_fill = fill;
    widget.bg_stroke = Stroke::new(1.0, outline);
    widget.fg_stroke = Stroke::new(1.0, text());
    widget.corner_radius = CornerRadius::same(CORNER_RADIUS);
}
