// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Enchant tab: what auto enchant stops at, how many relics it may use, its Start button and how it went.

use super::settings_tab::{FIELD_WIDTH, RESET_ALL_WIDTH};
use super::widgets;
use crate::settings::{MAX_ENCHANT_ROLLS, MIN_ENCHANT_ROLLS, Settings};
use crate::worker::Snapshot;
use eframe::egui::{self, Ui};

/// The enchants auto enchant stops at: typed, picked from the narrowed list, shown as tags.
const STOP_AT: super::shoot_first::Picker = super::shoot_first::Picker {
    label: "Stop at",
    placeholder: "Type an enchant",
    hint: "The roll stops when the rod gets any enchant listed here. Type a name (capitals, spaces and typos don't matter), then press Enter or click a suggestion. Click a tag to take it off.",
    salt: "enchant-stop-at",
    suggest: crate::fishnames::suggest_enchant,
};

/// The tab. True when Start or Stop was clicked.
pub fn show(ui: &mut Ui, settings: &mut Settings, snapshot: &Snapshot) -> bool {
    show_with(ui, settings, snapshot)
}

/// The tab.
pub(super) fn show_with(ui: &mut Ui, settings: &mut Settings, snapshot: &Snapshot) -> bool {
    let normal = Settings::default();
    let mut clicked = false;
    egui::ScrollArea::vertical().id_salt("enchant").auto_shrink([false, false]).show(ui, |ui| {
        widgets::explain(
            ui,
            "Hold a relic, stop the macro, then press Start. It rolls the rod in your first hotbar slot until the rod's card shows an enchant you list. F1 stops it.",
        );
        let chosen: Vec<String> = settings.enchant_targets.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect();
        if let Some(list) = super::shoot_first::pick(ui, &STOP_AT, &chosen) {
            settings.enchant_targets = list.join(", ");
        }
        widgets::setting_hint(ui, "Most rolls", Some("Each roll uses one relic."), |ui| {
            widgets::reset_icon(ui, &mut settings.enchant_max_rolls, normal.enchant_max_rolls);
            let drag = egui::DragValue::new(&mut settings.enchant_max_rolls).range(MIN_ENCHANT_ROLLS..=MAX_ENCHANT_ROLLS);
            ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
        ui.add_space(6.0);
        let (label, emphasis) =
            if snapshot.enchanting { ("Stop enchanting", widgets::Emphasis::Outline) } else { ("Start enchanting", widgets::Emphasis::Primary) };
        let size = egui::Vec2::new(RESET_ALL_WIDTH, widgets::CONTROL_HEIGHT);
        clicked = widgets::button(ui, &widgets::ButtonSpec { label, emphasis, size }).clicked();
        ui.add_space(6.0);
        if let Some(line) = snapshot.chore.as_deref().filter(|_| snapshot.enchanting) {
            ui.label(widgets::value(line));
        } else if let Some(note) = snapshot.note.as_deref() {
            ui.label(widgets::dim(note));
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_shows_its_fields_and_start_then_stop_while_rolling() {
        let mut settings = Settings::default();
        let idle = Snapshot::default();
        let text = crate::ui::headless_text(|ui| {
            show(ui, &mut settings, &idle);
        });
        assert!(text.contains("Stop at") && text.contains("Most rolls") && text.contains("Start enchanting"), "{text}");
        assert!(!text.contains("Auto rod recharge"), "it lives on the Rod tab: {text}");
        let rolling = Snapshot { enchanting: true, chore: Some("Enchanting \u{b7} roll 2".into()), ..Snapshot::default() };
        let text = crate::ui::headless_text(|ui| {
            show(ui, &mut settings, &rolling);
        });
        assert!(text.contains("Stop enchanting") && text.contains("roll 2"), "{text}");
    }
}
