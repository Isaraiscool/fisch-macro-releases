// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Totem dropdown: each totem with its icon on a band of its own colour. The 64 px icons are baked into the
//! exe from `assets/totems`, cut from the Fisch wiki's pictures.

use super::{theme, widgets};
use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, CornerRadius, Mesh, Painter, Pos2, Rect, Response,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};

pub struct Totem {
    /// The item's name in the game, which Auto Totem looks for on the hotbar.
    pub name: &'static str,
    png: &'static [u8],
    color: Color32,
}

/// Every totem: the shop ones cheapest first, then the rest, Rainbow last.
pub const TOTEMS: [Totem; 26] = [
    Totem { name: "Sundial Totem", png: include_bytes!("../../assets/totems/01.png"), color: Color32::from_rgb(214, 196, 60) },
    Totem { name: "Tempest Totem", png: include_bytes!("../../assets/totems/02.png"), color: Color32::from_rgb(40, 90, 230) },
    Totem { name: "Windset Totem", png: include_bytes!("../../assets/totems/03.png"), color: Color32::from_rgb(200, 200, 205) },
    Totem { name: "Smokescreen Totem", png: include_bytes!("../../assets/totems/04.png"), color: Color32::from_rgb(150, 150, 160) },
    Totem { name: "Meteor Totem", png: include_bytes!("../../assets/totems/05.png"), color: Color32::from_rgb(235, 90, 20) },
    Totem { name: "Avalanche Totem", png: include_bytes!("../../assets/totems/06.png"), color: Color32::from_rgb(70, 150, 210) },
    Totem { name: "Eclipse Totem", png: include_bytes!("../../assets/totems/07.png"), color: Color32::from_rgb(230, 165, 30) },
    Totem { name: "Blizzard Totem", png: include_bytes!("../../assets/totems/08.png"), color: Color32::from_rgb(80, 165, 215) },
    Totem { name: "Aurora Totem", png: include_bytes!("../../assets/totems/09.png"), color: Color32::from_rgb(80, 90, 240) },
    Totem { name: "Cursed Storm Totem", png: include_bytes!("../../assets/totems/10.png"), color: Color32::from_rgb(175, 205, 70) },
    Totem { name: "Zeus Storm Totem", png: include_bytes!("../../assets/totems/11.png"), color: Color32::from_rgb(225, 160, 20) },
    Totem { name: "Poseidon's Wrath Totem", png: include_bytes!("../../assets/totems/12.png"), color: Color32::from_rgb(20, 140, 220) },
    Totem { name: "Blue Moon Totem", png: include_bytes!("../../assets/totems/13.png"), color: Color32::from_rgb(40, 60, 235) },
    Totem { name: "Mutation Totem", png: include_bytes!("../../assets/totems/14.png"), color: Color32::from_rgb(30, 215, 30) },
    Totem { name: "Shiny Totem", png: include_bytes!("../../assets/totems/15.png"), color: Color32::from_rgb(225, 180, 70) },
    Totem { name: "Sparkling Totem", png: include_bytes!("../../assets/totems/16.png"), color: Color32::from_rgb(40, 210, 40) },
    Totem { name: "Starfall Totem", png: include_bytes!("../../assets/totems/17.png"), color: Color32::from_rgb(110, 140, 235) },
    Totem { name: "Megalodon Hunt Totem", png: include_bytes!("../../assets/totems/18.png"), color: Color32::from_rgb(230, 30, 30) },
    Totem { name: "Kraken Hunt Totem", png: include_bytes!("../../assets/totems/19.png"), color: Color32::from_rgb(20, 200, 100) },
    Totem { name: "Scylla Hunt Totem", png: include_bytes!("../../assets/totems/20.png"), color: Color32::from_rgb(200, 150, 90) },
    Totem { name: "Colossal Dragon Hunt Totem", png: include_bytes!("../../assets/totems/21.png"), color: Color32::from_rgb(20, 205, 240) },
    // Clearcast, Dripstone Collapse and Northstar Borealis use a stand-in icon until their game icons are fetched.
    Totem { name: "Clearcast Totem", png: include_bytes!("../../assets/totems/23.png"), color: Color32::from_rgb(200, 235, 245) },
    Totem { name: "Dripstone Collapse Totem", png: include_bytes!("../../assets/totems/24.png"), color: Color32::from_rgb(215, 140, 70) },
    Totem { name: "Brine Storm Totem", png: include_bytes!("../../assets/totems/25.png"), color: Color32::from_rgb(20, 220, 140) },
    Totem { name: "Northstar Borealis Totem", png: include_bytes!("../../assets/totems/26.png"), color: Color32::from_rgb(120, 210, 255) },
    Totem { name: "Rainbow Totem", png: include_bytes!("../../assets/totems/22.png"), color: Color32::from_rgb(230, 60, 200) },
];

const ROW_HEIGHT: f32 = 28.0;
const ICON: f32 = 22.0;
const LIST_HEIGHT: f32 = 220.0;
/// How long the list takes to open or close.
const OPEN_SECS: f32 = 0.25;
const TOGGLE_SIZE: f32 = 18.0;
/// The superellipse power: 2 is a circle, higher is squarer. 5 still reads as a square with soft corners.
const SQUIRCLE_POWER: f32 = 5.0;
/// How strong the colour band is at its left end, out of 255.
const BAND_ALPHA: u8 = 120;
const RAINBOW: [Color32; 6] = [
    Color32::from_rgb(235, 60, 60),
    Color32::from_rgb(240, 150, 40),
    Color32::from_rgb(235, 220, 60),
    Color32::from_rgb(60, 200, 90),
    Color32::from_rgb(60, 140, 235),
    Color32::from_rgb(160, 80, 230),
];

fn find(name: &str) -> Option<usize> {
    TOTEMS.iter().position(|totem| totem.name.eq_ignore_ascii_case(name.trim()))
}

/// The name shown: the game name without the word Totem, which every one has.
fn short(name: &str) -> &str {
    name.trim().strip_suffix(" Totem").unwrap_or(name.trim())
}

fn texture(ctx: &Context, index: usize) -> Option<TextureHandle> {
    let id = egui::Id::NULL.with(("totem-icon", index));
    if let Some(handle) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(handle);
    }
    let data = eframe::icon_data::from_png_bytes(TOTEMS[index].png).ok()?;
    let size = [usize::try_from(data.width).ok()?, usize::try_from(data.height).ok()?];
    let image = ColorImage::from_rgba_unmultiplied(size, &data.rgba);
    let handle = ctx.load_texture(format!("totem-{index}"), image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// The colours of the band, left to right; it always fades out on the right.
fn band(index: usize) -> Vec<Color32> {
    let fade = |color: Color32, alpha: u8| Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    if TOTEMS[index].name == "Rainbow Totem" {
        let mut stops: Vec<Color32> = RAINBOW.iter().map(|&color| fade(color, BAND_ALPHA)).collect();
        stops.push(Color32::TRANSPARENT);
        return stops;
    }
    vec![fade(TOTEMS[index].color, BAND_ALPHA), fade(TOTEMS[index].color, BAND_ALPHA / 4), Color32::TRANSPARENT]
}

/// A left-to-right gradient through `stops`, evenly spaced.
fn paint_gradient(painter: &Painter, rect: Rect, stops: &[Color32]) {
    let mut mesh = Mesh::default();
    let last = (stops.len().max(2) - 1) as f32;
    for (i, &color) in stops.iter().enumerate() {
        let x = rect.left() + rect.width() * i as f32 / last;
        mesh.colored_vertex(Pos2::new(x, rect.top()), color);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), color);
        if i > 0 {
            let at = u32::try_from(i * 2).unwrap_or(0);
            mesh.add_triangle(at - 2, at - 1, at);
            mesh.add_triangle(at - 1, at + 1, at);
        }
    }
    painter.add(mesh);
}

/// One totem: its colour band, icon and name, inside `rect`.
fn paint_totem(ui: &Ui, rect: Rect, index: Option<usize>, name: &str) {
    let painter = ui.painter().with_clip_rect(rect);
    let mut x = rect.left() + 6.0;
    if let Some(index) = index {
        paint_gradient(&painter, rect, &band(index));
        if let Some(icon) = texture(ui.ctx(), index) {
            let at = Rect::from_center_size(Pos2::new(x + ICON / 2.0, rect.center().y), Vec2::splat(ICON));
            painter.image(icon.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        x += ICON + 6.0;
    }
    painter.text(Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, short(name), theme::regular(theme::BODY), theme::text());
}

fn open_id(id: egui::Id) -> egui::Id {
    id.with("totem-picker-open")
}

fn is_open(ctx: &Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(open_id(id))).unwrap_or(false)
}

fn set_open(ctx: &Context, id: egui::Id, open: bool) {
    ctx.data_mut(|d| d.insert_temp(open_id(id), open));
}

/// Closes the list of the row `id`, as when rows move.
pub fn close(ctx: &Context, id: egui::Id) {
    set_open(ctx, id, false);
}

/// The field, `width` wide, showing the picked totem. A click opens or closes the list under the row.
pub fn field(ui: &mut Ui, id: egui::Id, name: &str, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_HEIGHT), Sense::click());
    let open = is_open(ui.ctx(), id);
    if response.clicked() {
        set_open(ui.ctx(), id, !open);
    }
    let radius = CornerRadius::same(theme::CORNER_RADIUS);
    let outline = if response.hovered() || open || response.has_focus() { theme::hover_outline() } else { theme::outline() };
    widgets::accessible(ui, &response, egui::Role::ComboBox, &format!("Totem: {}", if name.trim().is_empty() { "none" } else { name }), Some(open));
    ui.painter().rect_filled(rect, radius, theme::black());
    let inner = rect.shrink(1.0);
    let label = if name.trim().is_empty() { "Pick a totem" } else { name };
    paint_totem(ui, inner.with_max_x(inner.right() - 18.0), find(name), label);
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, outline), StrokeKind::Inside);
    response
}

/// The small arrow button that sits after the word Totem: a squircle outline, square-looking with smooth corners.
/// A click opens or closes the list; the arrow turns up while it is open.
pub fn toggle(ui: &mut Ui, id: egui::Id) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TOGGLE_SIZE), Sense::click());
    let open = is_open(ui.ctx(), id);
    if response.clicked() {
        set_open(ui.ctx(), id, !open);
    }
    let lit = response.hovered() || open || response.has_focus();
    let outline = if lit { theme::hover_outline() } else { theme::outline() };
    let fill = if response.hovered() { theme::hover() } else { theme::black() };
    widgets::accessible(ui, &response, egui::Role::Button, if open { "Close the totem list" } else { "Show every totem" }, None);
    let ring = squircle(rect.shrink(0.5));
    ui.painter().add(egui::Shape::convex_polygon(ring.clone(), fill, Stroke::NONE));
    ui.painter().add(egui::Shape::closed_line(ring, Stroke::new(1.0, outline)));
    let turn = ui.ctx().animate_bool_with_time_and_easing(open_id(id).with("arrow"), open, widgets::motion(OPEN_SECS), widgets::ease_out);
    let flip = 1.0 - 2.0 * turn;
    let centre = rect.center();
    let arrow = vec![centre + Vec2::new(-3.5, -2.0 * flip), centre + Vec2::new(3.5, -2.0 * flip), centre + Vec2::new(0.0, 2.0 * flip)];
    let color = if lit { theme::text() } else { theme::dim() };
    ui.painter().add(egui::Shape::convex_polygon(arrow, color, Stroke::NONE));
    response.on_hover_text(if open { "Close the totem list" } else { "Show every totem" })
}

/// What a small squircle button shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mini {
    Up,
    Down,
    Remove,
}

/// A small squircle button like the arrow after Totem, for moving a totem up or down the list or removing it.
pub fn mini_button(ui: &mut Ui, kind: Mini, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TOGGLE_SIZE), sense);
    let hovered = enabled && response.hovered();
    let what = match kind {
        Mini::Up => "Move up",
        Mini::Down => "Move down",
        Mini::Remove => "Remove",
    };
    widgets::accessible(ui, &response, egui::Role::Button, what, None);
    let ring = squircle(rect.shrink(0.5));
    ui.painter().add(egui::Shape::convex_polygon(ring.clone(), if hovered { theme::hover() } else { theme::black() }, Stroke::NONE));
    ui.painter().add(egui::Shape::closed_line(ring, Stroke::new(1.0, if hovered { theme::hover_outline() } else { theme::outline() })));
    let color = match (enabled, hovered) {
        (false, _) => theme::outline(),
        (true, true) => theme::text(),
        (true, false) => theme::dim(),
    };
    let c = rect.center();
    match kind {
        Mini::Up | Mini::Down => {
            let flip = if kind == Mini::Up { -1.0 } else { 1.0 };
            let arrow = vec![c + Vec2::new(-3.5, -2.0 * flip), c + Vec2::new(3.5, -2.0 * flip), c + Vec2::new(0.0, 2.0 * flip)];
            ui.painter().add(egui::Shape::convex_polygon(arrow, color, Stroke::NONE));
        }
        Mini::Remove => {
            let stroke = Stroke::new(1.3, color);
            ui.painter().line_segment([c + Vec2::new(-3.0, -3.0), c + Vec2::new(3.0, 3.0)], stroke);
            ui.painter().line_segment([c + Vec2::new(3.0, -3.0), c + Vec2::new(-3.0, 3.0)], stroke);
        }
    }
    let hint = match kind {
        Mini::Up => "Move up: a higher totem goes first",
        Mini::Down => "Move down",
        Mini::Remove => "Remove this totem",
    };
    response.on_hover_text(hint)
}

/// The outline of a superellipse filling `rect`: straight-looking sides that bend into the corners without the
/// kink a rounded rectangle has.
fn squircle(rect: Rect) -> Vec<Pos2> {
    const POINTS: usize = 48;
    let (a, b) = (rect.width() / 2.0, rect.height() / 2.0);
    let centre = rect.center();
    (0..POINTS)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / POINTS as f32;
            let (sin, cos) = angle.sin_cos();
            let bend = |v: f32| v.signum() * v.abs().powf(2.0 / SQUIRCLE_POWER);
            centre + Vec2::new(a * bend(cos), b * bend(sin))
        })
        .collect()
}

/// The list of totems under the Totem row. It slides open with an ease-out and closes once one is picked.
/// True when `name` was changed.
pub fn list(ui: &mut Ui, id: egui::Id, name: &mut String) -> bool {
    let open = is_open(ui.ctx(), id);
    let shown = ui.ctx().animate_bool_with_time_and_easing(open_id(id).with("list"), open, widgets::motion(OPEN_SECS), widgets::ease_out);
    if shown <= 0.0 {
        return false;
    }
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, LIST_HEIGHT * shown), Sense::hover());
    let mut picked = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(rect.min, Vec2::new(width, LIST_HEIGHT))));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.multiply_opacity(shown);
    egui::ScrollArea::vertical().id_salt(id.with("totem-list")).max_height(LIST_HEIGHT).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (index, totem) in TOTEMS.iter().enumerate() {
            let (row, hit) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
            if hit.hovered() || hit.has_focus() || find(name) == Some(index) {
                ui.painter().rect_filled(row, 4.0, theme::active());
            }
            widgets::accessible(ui, &hit, egui::Role::ListBoxOption, totem.name, Some(find(name) == Some(index)));
            paint_totem(ui, row, Some(index), totem.name);
            if hit.clicked() && open {
                picked = Some(index);
            }
        }
    });
    let Some(index) = picked else { return false };
    *name = TOTEMS[index].name.to_string();
    set_open(ui.ctx(), id, false);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_totem_icon_decodes_to_64_px() {
        for totem in &TOTEMS {
            let data = eframe::icon_data::from_png_bytes(totem.png).expect("totem PNG decodes");
            assert_eq!((data.width, data.height), (64, 64), "{}", totem.name);
        }
    }

    #[test]
    fn names_are_found_in_any_case_and_shown_without_totem() {
        assert_eq!(find("sundial totem"), Some(0));
        assert_eq!(find("Nope"), None);
        assert_eq!(short("Colossal Dragon Hunt Totem"), "Colossal Dragon Hunt");
        assert_eq!(band(find("Rainbow Totem").unwrap()).len(), 7, "the Rainbow band has every colour");
        assert!(find("northstar borealis totem").is_some());
    }

    #[test]
    fn the_dropdown_draws_the_picked_totem_with_its_band() {
        let mut name = "Aurora Totem".to_string();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            field(ui, egui::Id::NULL, &name, 190.0);
            list(ui, egui::Id::NULL, &mut name);
        });
        output.textures_delta.clear();
        let meshes = output.shapes.iter().filter(|clipped| matches!(clipped.shape, egui::Shape::Mesh(_))).count();
        assert!(meshes >= 2, "the band and the icon are drawn");
    }

    #[test]
    fn the_squircle_stays_inside_its_square_and_reaches_its_sides() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(18.0));
        let ring = squircle(rect);
        assert!(ring.iter().all(|p| rect.expand(0.01).contains(*p)));
        assert!(ring.iter().any(|p| (p.x - 18.0).abs() < 0.01) && ring.iter().any(|p| p.y.abs() < 0.01));
        let corner = ring.iter().map(|p| p.distance(Pos2::new(18.0, 18.0))).fold(f32::MAX, f32::min);
        assert!(corner > 1.0 && corner < 4.0, "the corner is rounded but square-looking: {corner}");
    }

    #[test]
    fn the_list_is_hidden_until_the_field_opens_it() {
        let ctx = egui::Context::default();
        let mut name = String::new();
        let mut height = 0.0;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| height = ui.vertical(|ui| list(ui, egui::Id::NULL, &mut name)).response.rect.height());
        assert!(height < 1.0, "closed: no room taken");
        set_open(&ctx, egui::Id::NULL, true);
        let mut input = egui::RawInput::default();
        for frame in 0..30 {
            input.time = Some(f64::from(frame) * 0.02);
            let _ = ctx.run_ui(input.clone(), |ui| height = ui.vertical(|ui| list(ui, egui::Id::NULL, &mut name)).response.rect.height());
        }
        assert!((height - LIST_HEIGHT).abs() < 1.0, "open after the animation: {height}");
    }
}
