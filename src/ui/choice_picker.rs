// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! A plain dropdown for a text setting: a field that shows the choice, and under its row a list that eases open
//! and closes once a choice is made. The first choice stands for an empty value.

use super::{theme, widgets};
use eframe::egui::{self, Align2, Context, CornerRadius, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

const ROW_HEIGHT: f32 = 24.0;
const LIST_MAX_HEIGHT: f32 = 200.0;
/// How long the list takes to open or close.
const OPEN_SECS: f32 = 0.25;

fn open_id(id: egui::Id) -> egui::Id {
    id.with("choice-picker-open")
}

fn is_open(ctx: &Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(open_id(id))).unwrap_or(false)
}

fn set_open(ctx: &Context, id: egui::Id, open: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(open_id(id), open);
        // Every open starts with an empty search.
        d.insert_temp(query_id(id), String::new());
    });
}

fn query_id(id: egui::Id) -> egui::Id {
    open_id(id).with("query")
}

fn enter_id(id: egui::Id) -> egui::Id {
    open_id(id).with("enter")
}

/// The choices that fit the typed search, by their place in `choices`. An empty search keeps them all; a search
/// keeps the names that hold it (case, spaces and signs ignored), or the closest names when none does.
fn filtered(choices: &[&str], query: &str) -> Vec<usize> {
    let typed = crate::fishnames::key(query);
    if typed.is_empty() {
        return (0..choices.len()).collect();
    }
    let holding: Vec<usize> = (1..choices.len()).filter(|&index| crate::fishnames::key(choices[index]).contains(&typed)).collect();
    if !holding.is_empty() {
        return holding;
    }
    let close = crate::fishnames::suggest_among(choices.iter().skip(1).copied(), query, 5);
    close.iter().filter_map(|name| choices.iter().position(|choice| choice == name)).collect()
}

/// The size of a rod's icon, which stands before its name.
const ICON: f32 = 20.0;

/// Paints a choice into `row`: its icon when it is a rod (no weather shares a rod's name), then its text.
fn paint_choice(ui: &Ui, row: Rect, text: &str, color: egui::Color32) {
    let icon = Rect::from_min_size(row.left_center() + Vec2::new(6.0, -ICON / 2.0), Vec2::splat(ICON));
    let left = if super::rod_icons::paint(ui, icon, text) { 6.0 + ICON + 6.0 } else { 8.0 };
    ui.painter().text(row.left_center() + Vec2::new(left, 0.0), Align2::LEFT_CENTER, text, theme::regular(theme::BODY + 0.5), color);
}

/// Closes the list of the field `id`, as when its row moves or goes.
pub fn close(ctx: &Context, id: egui::Id) {
    set_open(ctx, id, false);
}

/// The shown text for `value`: the first choice when it is empty, otherwise the value itself.
fn shown<'a>(value: &'a str, choices: &[&'a str]) -> &'a str {
    if value.trim().is_empty() { choices.first().copied().unwrap_or("") } else { value }
}

/// The field, `width` wide, with an arrow that turns while the list is open. A click opens or closes the list;
/// while it is open, typing searches it and Enter takes the first choice left.
pub fn field(ui: &mut Ui, id: egui::Id, value: &str, choices: &[&str], width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, widgets::CONTROL_HEIGHT), Sense::click());
    let was_open = is_open(ui.ctx(), id);
    if response.clicked() {
        set_open(ui.ctx(), id, !was_open);
    }
    let open = is_open(ui.ctx(), id);
    let radius = CornerRadius::same(theme::CORNER_RADIUS);
    let lit = response.hovered() || open || response.has_focus();
    widgets::accessible(ui, &response, egui::Role::ComboBox, &format!("{}: {}", widgets::row_label(ui), shown(value, choices)), Some(open));
    let painter = ui.painter().clone();
    painter.rect_filled(rect, radius, theme::black());
    painter.rect_stroke(rect, radius, Stroke::new(1.0, if lit { theme::hover_outline() } else { theme::outline() }), StrokeKind::Inside);
    if open {
        // The search box over the field, left of the arrow.
        let mut query = ui.ctx().data(|d| d.get_temp::<String>(query_id(id))).unwrap_or_default();
        let area = Rect::from_min_max(rect.min + Vec2::new(4.0, 2.0), rect.max - Vec2::new(24.0, 2.0));
        let edit = egui::TextEdit::singleline(&mut query)
            .id(open_id(id).with("search"))
            .frame(egui::Frame::NONE)
            .hint_text(egui::RichText::new(format!("Search {}", shown(value, choices))).color(theme::dim()))
            .font(theme::regular(theme::BODY + 0.5))
            .align(Align2::LEFT_CENTER);
        let typed = ui.put(area, edit);
        if !was_open {
            typed.request_focus();
        }
        if typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            ui.ctx().data_mut(|d| d.insert_temp(enter_id(id), true));
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            set_open(ui.ctx(), id, false);
        }
        ui.ctx().data_mut(|d| d.insert_temp(query_id(id), query));
    } else {
        let color = if value.trim().is_empty() { theme::dim() } else { theme::text() };
        paint_choice(ui, rect, shown(value, choices), color);
    }
    let turn = ui.ctx().animate_bool_with_time_and_easing(open_id(id).with("arrow"), open, widgets::motion(OPEN_SECS), widgets::ease_out);
    let flip = 1.0 - 2.0 * turn;
    let centre = rect.right_center() - Vec2::new(12.0, 0.0);
    let arrow = vec![centre + Vec2::new(-3.5, -2.0 * flip), centre + Vec2::new(3.5, -2.0 * flip), centre + Vec2::new(0.0, 2.0 * flip)];
    painter.add(egui::Shape::convex_polygon(arrow, if lit { theme::text() } else { theme::dim() }, Stroke::NONE));
    response
}

/// The list under the row, eased open while the field is open. A click on a choice sets `value` (the first choice
/// sets it empty) and closes the list. True when the value changed.
pub fn list(ui: &mut Ui, id: egui::Id, value: &mut String, choices: &[&str]) -> bool {
    list_inner(ui, id, value, choices, false)
}

/// As `list`, and a search that names no choice exactly adds a last row that takes the typed name itself, for
/// names the list does not hold (a rod the game has not shown yet).
pub fn list_or_typed(ui: &mut Ui, id: egui::Id, value: &mut String, choices: &[&str]) -> bool {
    list_inner(ui, id, value, choices, true)
}

/// The typed name a search offers as its own row: trimmed, and only when no choice already has that name.
fn typed_choice(choices: &[&str], query: &str) -> Option<String> {
    let typed = query.trim();
    let known = choices.iter().skip(1).any(|choice| crate::fishnames::key(choice) == crate::fishnames::key(typed));
    (!typed.is_empty() && !known).then(|| typed.to_string())
}

fn list_inner(ui: &mut Ui, id: egui::Id, value: &mut String, choices: &[&str], typed_row: bool) -> bool {
    let open = is_open(ui.ctx(), id);
    let shown_part = ui.ctx().animate_bool_with_time_and_easing(open_id(id).with("list"), open, widgets::motion(OPEN_SECS), widgets::ease_out);
    if shown_part <= 0.0 {
        return false;
    }
    let query = ui.ctx().data(|d| d.get_temp::<String>(query_id(id))).unwrap_or_default();
    let typed = if typed_row { typed_choice(choices, &query) } else { None };
    // The typed name's row stands in for the close guesses: they would only be typos of other names.
    let fits = if typed.is_some() { filtered(choices, &query).into_iter().filter(|&i| crate::fishnames::key(choices[i]).contains(&crate::fishnames::key(&query))).collect() } else { filtered(choices, &query) };
    let enter = ui.ctx().data_mut(|d| d.remove_temp::<bool>(enter_id(id))).unwrap_or(false);
    let rows = fits.len() + usize::from(typed.is_some());
    let full = (rows.max(1) as f32 * (ROW_HEIGHT + 2.0)).min(LIST_MAX_HEIGHT);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, full * shown_part), Sense::hover());
    let mut picked = None;
    let mut picked_typed = false;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(rect.min, Vec2::new(width, full))));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.multiply_opacity(shown_part);
    egui::ScrollArea::vertical().id_salt(id.with("choice-list")).max_height(full).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let current = shown(value, choices).to_string();
        if fits.is_empty() && typed.is_none() {
            ui.label(egui::RichText::new("No match").color(theme::dim()));
        }
        for &index in &fits {
            let choice = &choices[index];
            let (row, hit) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
            let chosen = current.eq_ignore_ascii_case(choice);
            if hit.hovered() || hit.has_focus() || chosen {
                ui.painter().rect_filled(row, 4.0, theme::active());
            }
            widgets::accessible(ui, &hit, egui::Role::ListBoxOption, choice, Some(chosen));
            if ui.is_rect_visible(row) {
                paint_choice(ui, row, choice, if index == 0 { theme::dim() } else { theme::text() });
            }
            if hit.clicked() && open {
                picked = Some(index);
            }
        }
        if let Some(name) = &typed {
            let (row, hit) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
            if hit.hovered() || hit.has_focus() {
                ui.painter().rect_filled(row, 4.0, theme::active());
            }
            let label = format!("Use \u{201c}{name}\u{201d}");
            widgets::accessible(ui, &hit, egui::Role::ListBoxOption, &label, Some(false));
            ui.painter().text(row.left_center() + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, &label, theme::regular(theme::BODY + 0.5), theme::text());
            if hit.clicked() && open {
                picked_typed = true;
            }
        }
    });
    if enter && open && picked.is_none() && !picked_typed {
        // Enter takes the first fit, or the typed name when nothing fits it.
        match fits.first() {
            Some(&first) => picked = Some(first),
            None => picked_typed = typed.is_some(),
        }
    }
    let new_value = if picked_typed {
        typed.unwrap_or_default()
    } else {
        let Some(index) = picked else { return false };
        if index == 0 { String::new() } else { choices[index].to_string() }
    };
    set_open(ui.ctx(), id, false);
    let changed = *value != new_value;
    *value = new_value;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_no_choice_has_is_offered_as_typed() {
        let choices = ["Pick a rod", "Noiseform", "Castbound"];
        assert_eq!(typed_choice(&choices, " Krampus's Rod "), Some("Krampus's Rod".into()));
        assert_eq!(typed_choice(&choices, "noise form"), None, "a listed rod is picked from the list");
        assert_eq!(typed_choice(&choices, "  "), None);
    }

    #[test]
    fn a_search_keeps_the_names_that_hold_it_or_the_closest() {
        let choices = ["Pick a rod", "Carrot Rod", "Noiseform", "Seraphic Rod"];
        assert_eq!(filtered(&choices, ""), [0, 1, 2, 3]);
        assert_eq!(filtered(&choices, "ROD"), [1, 3]);
        assert_eq!(filtered(&choices, "noise form"), [2]);
        assert_eq!(filtered(&choices, "noisefrom").first(), Some(&2), "a typo still finds it");
    }

    #[test]
    fn an_empty_value_shows_the_first_choice() {
        assert_eq!(shown("", &["Any weather", "Rain"]), "Any weather");
        assert_eq!(shown("Rain", &["Any weather", "Rain"]), "Rain");
    }

    #[test]
    fn the_list_is_hidden_until_the_field_opens_it() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut value = String::new();
        let mut changed = true;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            field(ui, egui::Id::NULL, &value, &["Any", "Rain"], 150.0);
            changed = list(ui, egui::Id::NULL, &mut value, &["Any", "Rain"]);
        });
        assert!(!changed && value.is_empty());
    }
}
