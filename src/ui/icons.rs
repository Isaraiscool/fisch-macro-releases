// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The app logo and the two pin icons. The PNGs are baked into the exe: the logo is the 256 px app icon,
//! the pins are white 64 px renders of `assets/icon/pin-*.svg`, tinted when drawn.

use super::theme;
use eframe::egui::{self, ColorImage, Context, Pos2, Response, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use std::sync::Arc;

const LOGO_PNG: &[u8] = include_bytes!("../../assets/icon/icon-256.png");
const PIN_ON_PNG: &[u8] = include_bytes!("../../assets/icon/pin-on.png");
const PIN_OFF_PNG: &[u8] = include_bytes!("../../assets/icon/pin-off.png");

#[derive(Clone, Copy)]
pub enum Image {
    Logo,
    PinOn,
    PinOff,
}

impl Image {
    fn png(self) -> &'static [u8] {
        match self {
            Self::Logo => LOGO_PNG,
            Self::PinOn => PIN_ON_PNG,
            Self::PinOff => PIN_OFF_PNG,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Logo => "icon-logo",
            Self::PinOn => "icon-pin-on",
            Self::PinOff => "icon-pin-off",
        }
    }
}

/// The window and taskbar icon.
pub fn window_icon() -> Arc<egui::IconData> {
    // The PNG is a checked-in asset, so a decode failure is a build bug the tests catch.
    Arc::new(eframe::icon_data::from_png_bytes(LOGO_PNG).expect("the app icon PNG decodes"))
}

fn decode(image: Image) -> Option<ColorImage> {
    let data = eframe::icon_data::from_png_bytes(image.png()).ok()?;
    let size = [usize::try_from(data.width).ok()?, usize::try_from(data.height).ok()?];
    Some(ColorImage::from_rgba_unmultiplied(size, &data.rgba))
}

/// The image as a texture, uploaded once and kept in the context.
pub fn texture(ctx: &Context, image: Image) -> Option<TextureHandle> {
    let id = egui::Id::NULL.with(("icons", image.name()));
    if let Some(handle) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(handle);
    }
    let handle = ctx.load_texture(image.name(), decode(image)?, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// Diameter of the drawn info circle, and the larger square that reacts to the pointer.
const INFO_SIZE: f32 = 13.0;
const INFO_HIT: f32 = 20.0;

/// A small circled "i". Hovering it shows `hint`. It takes a slightly larger square than it draws.
pub fn info_icon(ui: &mut Ui, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(INFO_HIT), Sense::click());
    // A click pins the hint open; the next click anywhere else, or on the icon again, closes it.
    let pinned_id = response.id.with("pinned");
    let mut pinned = ui.data(|data| data.get_temp::<bool>(pinned_id).unwrap_or(false));
    if response.clicked() {
        pinned = !pinned;
    } else if pinned && ui.input(|input| input.pointer.any_click()) && !response.hovered() {
        pinned = false;
    }
    ui.data_mut(|data| data.insert_temp(pinned_id, pinned));
    if pinned && !response.hovered() {
        response.show_tooltip_text(hint);
    }
    let color = if response.hovered() || pinned || response.has_focus() { theme::text() } else { theme::dim() };
    super::widgets::accessible(ui, &response, egui::Role::Button, &format!("Help: {hint}"), None);
    let stroke = Stroke::new(1.0, color);
    let painter = ui.painter();
    let center = rect.center();
    let radius = INFO_SIZE / 2.0;
    painter.circle_stroke(center, radius, stroke);
    painter.circle_filled(center + Vec2::new(0.0, -radius * 0.45), 0.9, color);
    painter.line_segment([Pos2::new(center.x, center.y - radius * 0.1), Pos2::new(center.x, center.y + radius * 0.5)], Stroke::new(1.3, color));
    response.on_hover_cursor(egui::CursorIcon::Help).on_hover_text(hint).on_disabled_hover_text(hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_info_icon_takes_space_and_paints_a_circle_dot_and_bar() {
        let mut size = Vec2::ZERO;
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| size = info_icon(ui, "hint").rect.size());
        output.textures_delta.clear();
        assert!(size.x > INFO_SIZE && size.y > INFO_SIZE, "the hover area is larger than the drawing");
        let shapes: Vec<_> = output.shapes.iter().map(|clipped| &clipped.shape).collect();
        let has = |f: fn(&egui::Shape) -> bool| shapes.iter().any(|shape| f(shape));
        assert!(has(|s| matches!(s, egui::Shape::Circle(c) if c.fill == egui::Color32::TRANSPARENT)), "the ring");
        assert!(has(|s| matches!(s, egui::Shape::Circle(c) if c.fill != egui::Color32::TRANSPARENT)), "the dot");
        assert!(has(|s| matches!(s, egui::Shape::LineSegment { .. })), "the bar");
    }

    #[test]
    fn the_logo_decodes_to_the_256_px_icon() {
        let icon = window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }

    #[test]
    fn the_pins_decode_white_with_a_shape() {
        for image in [Image::PinOn, Image::PinOff] {
            let data = eframe::icon_data::from_png_bytes(image.png()).expect("pin PNG decodes");
            assert_eq!((data.width, data.height), (64, 64));
            let drawn: Vec<&[u8; 4]> = data.rgba.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).collect();
            assert!(drawn.len() > 200, "the pin has pixels");
            assert!(drawn.iter().filter(|px| px[3] > 128).all(|px| px[..3].iter().all(|&c| c >= 250)), "the pin is white so it can be tinted");
        }
        // The outline leaves the middle of the head empty; the filled pin does not.
        let area = |image| decode(image).map_or(0, |img| img.pixels().iter().filter(|c| c.a() > 0).count());
        assert!(area(Image::PinOn) > area(Image::PinOff));
    }
}
