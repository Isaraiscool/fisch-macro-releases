// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The harpoon's Shoot first row on the Main tab: one text box that suggests fish names as you type (typos put
//! right), and the chosen fish as small tags, each with a × that takes it off.

use super::{icons, theme, widgets};
use crate::fishnames;
use crate::ui::main_tab::MainAction;
use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

const LABEL: &str = "Shoot first";
const PLACEHOLDER: &str = "Type a fish name";
const HINT: &str = "Fish listed here are shot before any other while they are in view and in range; with none of them around, the Target row picks as usual. Type a name (capitals, spaces and typos don't matter), then press Enter or click a suggestion. Click a tag to take it off.";
const ROW_HEIGHT: f32 = 22.0;
const TAG_HEIGHT: f32 = 20.0;
/// How long the suggestions take to ease open.
const OPEN_SECS: f32 = 0.2;

/// One type-and-pick row: its label, box text, hint, where its state is kept, and what it suggests.
pub struct Picker {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub hint: &'static str,
    pub salt: &'static str,
    pub suggest: fn(&str) -> Vec<String>,
}

const FISH: Picker = Picker { label: LABEL, placeholder: PLACEHOLDER, hint: HINT, salt: "shoot-first", suggest: fish_suggestions };

fn fish_suggestions(typed: &str) -> Vec<String> {
    fishnames::suggest(typed, fishnames::SUGGESTIONS)
}

fn text_id(picker: &Picker) -> egui::Id {
    egui::Id::NULL.with((picker.salt, "text"))
}

fn field_id(picker: &Picker) -> egui::Id {
    egui::Id::NULL.with((picker.salt, "field"))
}

fn list_rect_id(picker: &Picker) -> egui::Id {
    egui::Id::NULL.with((picker.salt, "list-rect"))
}

/// The list with `name` added, unless it is in already (in any case).
fn with_added(list: &[String], name: &str) -> Vec<String> {
    let mut next = list.to_vec();
    if !next.iter().any(|kept| kept.eq_ignore_ascii_case(name)) {
        next.push(name.to_string());
    }
    next
}

/// The row, the suggestions under the box while it is being typed in, and the tags.
pub fn show(ui: &mut Ui, chosen: &[String], action: &mut Option<MainAction>) {
    if let Some(list) = pick(ui, &FISH, chosen) {
        *action = Some(MainAction::ShootFirst(list));
    }
}

/// Any type-and-pick row: the new list when a name was added or taken off.
pub fn pick(ui: &mut Ui, picker: &Picker, chosen: &[String]) -> Option<Vec<String>> {
    let ctx = ui.ctx().clone();
    let mut text = ctx.data(|d| d.get_temp::<String>(text_id(picker))).unwrap_or_default();
    let focused = ctx.memory(|m| m.has_focus(field_id(picker)));
    let over_list = ctx.data(|d| d.get_temp::<Rect>(list_rect_id(picker))).zip(ctx.pointer_hover_pos()).is_some_and(|(rect, pos)| rect.contains(pos));
    let open = !text.trim().is_empty() && (focused || over_list);
    let changed = draw(ui, picker, chosen, &mut text, open);
    ctx.data_mut(|d| d.insert_temp(text_id(picker), text));
    changed
}

/// Draws the row with `text` in the box and, when `open`, its suggestions. The new list when it changed.
fn draw(ui: &mut Ui, picker: &Picker, chosen: &[String], text: &mut String, open: bool) -> Option<Vec<String>> {
    let mut changed = None;
    let suggestions = if text.trim().is_empty() { Vec::new() } else { (picker.suggest)(text) };
    let mut field_rect = Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(picker.label).color(theme::dim()).font(theme::regular(theme::BODY)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icons::info_icon(ui, picker.hint);
            let field = egui::TextEdit::singleline(text).id(field_id(picker)).hint_text(picker.placeholder).desired_width(ui.available_width());
            let response = ui.add_sized([ui.available_width(), widgets::CONTROL_HEIGHT], field);
            field_rect = response.rect;
            // Up and Down move the highlight through the suggestions; Enter adds the highlighted one.
            let pick_id = list_rect_id(picker).with("pick");
            let mut pick = ui.data(|d| d.get_temp::<usize>(pick_id)).unwrap_or(0);
            if response.has_focus() && !suggestions.is_empty() {
                let (down, up) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp)));
                if down {
                    pick = (pick + 1) % suggestions.len();
                }
                if up {
                    pick = (pick + suggestions.len() - 1) % suggestions.len();
                }
            }
            pick = pick.min(suggestions.len().saturating_sub(1));
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if let Some(top) = suggestions.get(pick) {
                    changed = Some(with_added(chosen, top));
                    text.clear();
                }
                pick = 0;
                response.request_focus();
            }
            ui.data_mut(|d| d.insert_temp(pick_id, pick));
        });
    });
    if let Some(picked) = suggestion_list(ui, picker, field_rect, &suggestions, open) {
        changed = Some(with_added(chosen, &picked));
        text.clear();
        ui.memory_mut(|m| m.request_focus(field_id(picker)));
    }
    if let Some(gone) = tags(ui, chosen) {
        changed = Some(chosen.iter().filter(|name| **name != gone).cloned().collect());
    }
    changed
}

/// The suggestions under the box, eased open over what is below it. The one clicked.
fn suggestion_list(ui: &mut Ui, picker: &Picker, field: Rect, suggestions: &[String], open: bool) -> Option<String> {
    let ctx = ui.ctx().clone();
    let shown = ctx.animate_bool_with_time_and_easing(list_rect_id(picker).with("open"), open && !suggestions.is_empty(), widgets::motion(OPEN_SECS), widgets::ease_out);
    if shown <= 0.0 || suggestions.is_empty() || !field.is_finite() {
        ctx.data_mut(|d| d.remove::<Rect>(list_rect_id(picker)));
        return None;
    }
    let full = Rect::from_min_size(field.left_bottom() + Vec2::new(0.0, 2.0), Vec2::new(field.width(), suggestions.len() as f32 * ROW_HEIGHT + 4.0));
    let visible = Rect::from_min_size(full.min, Vec2::new(full.width(), full.height() * shown));
    ctx.data_mut(|d| d.insert_temp(list_rect_id(picker), visible));
    let mut picked = None;
    let pick = ctx.data(|d| d.get_temp::<usize>(list_rect_id(picker).with("pick"))).unwrap_or(0);
    egui::Area::new(list_rect_id(picker).with("area")).order(egui::Order::Foreground).fixed_pos(full.min).show(&ctx, |ui| {
        ui.set_clip_rect(visible);
        ui.multiply_opacity(shown);
        let radius = CornerRadius::same(theme::CORNER_RADIUS);
        ui.painter().rect_filled(full, radius, theme::black());
        ui.painter().rect_stroke(full, radius, Stroke::new(1.0, theme::outline()), StrokeKind::Inside);
        for (index, name) in suggestions.iter().enumerate() {
            let row = Rect::from_min_size(full.min + Vec2::new(2.0, 2.0 + index as f32 * ROW_HEIGHT), Vec2::new(full.width() - 4.0, ROW_HEIGHT));
            let hit = ui.interact(row, list_rect_id(picker).with(index), Sense::click());
            // The highlighted one (the top one, or where the arrow keys moved) is what Enter takes.
            if hit.hovered() || index == pick {
                ui.painter().rect_filled(row, 4.0, theme::active());
            }
            widgets::accessible(ui, &hit, egui::Role::ListBoxOption, name, Some(index == pick));
            ui.painter().text(row.left_center() + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, name, theme::regular(theme::BODY + 0.5), theme::text());
            if hit.clicked() && open {
                picked = Some(name.clone());
            }
        }
        ui.allocate_rect(visible, Sense::hover());
    });
    picked
}

/// The chosen fish as small tags that wrap to the next line. The one whose tag was clicked.
fn tags(ui: &mut Ui, chosen: &[String]) -> Option<String> {
    if chosen.is_empty() {
        return None;
    }
    let mut gone = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        for name in chosen {
            let font = theme::regular(theme::SMALL + 1.0);
            let label = format!("{name}  \u{d7}");
            let galley = ui.painter().layout_no_wrap(label, font, theme::text());
            let width = (galley.size().x + 14.0).min(ui.max_rect().width());
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, TAG_HEIGHT), Sense::click());
            let lit = response.hovered() || response.has_focus();
            widgets::accessible(ui, &response, egui::Role::Button, &format!("Remove {name}"), None);
            ui.painter().rect_filled(rect, CornerRadius::same(theme::CORNER_RADIUS), theme::active());
            ui.painter().rect_stroke(rect, CornerRadius::same(theme::CORNER_RADIUS), Stroke::new(1.0, if lit { theme::hover_outline() } else { theme::outline() }), StrokeKind::Inside);
            let text_pos = rect.left_center() + Vec2::new(7.0, -galley.size().y / 2.0);
            ui.painter().with_clip_rect(rect).galley(text_pos, galley, theme::text());
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                gone = Some(name.clone());
            }
        }
    });
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_added_once_in_any_case() {
        let list = vec!["Cod".to_string()];
        assert_eq!(with_added(&list, "Scalloped Hammerhead"), vec!["Cod".to_string(), "Scalloped Hammerhead".to_string()]);
        assert_eq!(with_added(&list, "cod"), list);
    }

    #[test]
    fn the_row_shows_the_box_the_tags_and_the_suggestions_while_typing() {
        let chosen = vec!["Scalloped Hammerhead".to_string(), "Cod".to_string()];
        let text = crate::ui::headless_text(|ui| {
            let mut typed = "scaloped hamerhead".to_string();
            draw(ui, &FISH, &chosen, &mut typed, true);
        });
        assert!(text.contains(LABEL), "{text}");
        assert!(text.contains("Cod  \u{d7}") && text.contains("Scalloped Hammerhead  \u{d7}"), "{text}");
        let empty = crate::ui::headless_text(|ui| {
            draw(ui, &FISH, &[], &mut String::new(), false);
        });
        assert!(empty.contains(PLACEHOLDER) && !empty.contains('\u{d7}'), "{empty}");
    }
}
