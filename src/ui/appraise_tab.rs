// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Appraise tab : the Appraise mode switch, what auto appraise stops at, its limits and how
//! the run goes. In Appraise mode the start key and the Main tab's Start run auto appraise instead of fishing.

use super::settings_tab::FIELD_WIDTH;
use super::widgets;
use crate::settings::{FunctionKey, MAX_APPRAISE_CAP, MAX_APPRAISE_TRIES, MAX_APPRAISE_WEIGHT_KG, MIN_APPRAISE_CAP, MIN_APPRAISE_TRIES, Settings};
use eframe::egui::{self, Ui};

/// How many mutation boxes stand in one row of the mutation list.
const MUTATION_COLUMNS: usize = 3;
const GROUP_GAP: f32 = 8.0;

/// What the tab shows of the worker: whether a run is on and its status line.
#[derive(Debug, Clone, Copy)]
pub struct AppraiseView<'a> {
    pub running: bool,
    /// Tries, C$ spent and the last result, or how the last run ended.
    pub status: Option<&'a str>,
    /// A note from the worker, such as why Start was refused.
    pub note: Option<&'a str>,
    /// The start and stop key, named in the switch.
    pub hotkey: FunctionKey,
}

impl Default for AppraiseView<'_> {
    fn default() -> Self {
        Self { running: false, status: None, note: None, hotkey: FunctionKey::F1 }
    }
}

/// The big Appraise mode button's text: what the mode is and what the key does in it.
pub fn mode_label(on: bool, key: FunctionKey) -> String {
    if on {
        format!("Appraise mode ON  \u{b7}  {} starts and stops", key.label())
    } else {
        "Appraise mode OFF".to_string()
    }
}

/// The tab. The start key starts and stops a run; turning the mode off stops it too.
pub fn show(ui: &mut Ui, settings: &mut Settings, view: AppraiseView) {
    let normal = Settings::default();
    egui::ScrollArea::vertical().id_salt("appraise").auto_shrink([false, false]).show(ui, |ui| {
        // The big switch: on, the start key and Main's Start appraise instead of fishing; off, they fish.
        let on = settings.auto_appraise;
        let emphasis = if on { widgets::Emphasis::Primary } else { widgets::Emphasis::Outline };
        let label = mode_label(on, view.hotkey);
        let size = egui::Vec2::new(ui.available_width(), widgets::BUTTON_HEIGHT + 8.0);
        let toggle = widgets::button(ui, &widgets::ButtonSpec { label: &label, emphasis, size });
        if toggle.clicked() {
            settings.auto_appraise = !on;
        }
        ui.add_space(6.0);
        if let Some(status) = view.status {
            ui.add(egui::Label::new(if view.running { widgets::value(status) } else { widgets::dim(status) }).wrap());
        }
        if let Some(note) = view.note {
            widgets::warning(ui, note);
        }
        if settings.auto_appraise && crate::appraise::Goal::from_settings(settings).is_empty() {
            widgets::warning(ui, "Tick a mutation or turn a rule on.");
        }
        ui.add_space(4.0);
        let key = view.hotkey.label();
        widgets::explain(ui, &format!("Stand at the Appraiser with the fish in hand, then press {key}. It stops at what you pick below."));
        ui.add_space(GROUP_GAP);
        widgets::caption_hint(ui, "Stop at these mutations", "Stops as soon as the fish has one of the ticked mutations.");
        mutations(ui, settings);
        let typed = "More mutations, comma separated, such as Clowned. Matched as the first word of the fish's name.";
        widgets::setting_hint(ui, "Other mutations", Some(typed), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_custom_mutations, normal.appraise_custom_mutations.clone());
            let field = egui::TextEdit::singleline(&mut settings.appraise_custom_mutations).desired_width(widgets::row_field_width(ui));
            ui.add(field.hint_text("Clowned"));
        });
        ui.add_space(GROUP_GAP);
        widgets::caption(ui, "Also stop on");
        let unreadable = "Read from the info over the fish in your hand. A run will not start while it cannot be read.";
        widgets::setting_hint(ui, "Shiny", Some(unreadable), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_stop_shiny, normal.appraise_stop_shiny);
            widgets::switch(ui, &mut settings.appraise_stop_shiny);
        });
        widgets::setting_hint(ui, "Sparkling", Some(unreadable), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_stop_sparkling, normal.appraise_stop_sparkling);
            widgets::switch(ui, &mut settings.appraise_stop_sparkling);
        });
        widgets::setting_hint(ui, "Weight at least", Some("Stops when the fish weighs this much or more. 0 is off."), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_min_weight_kg, normal.appraise_min_weight_kg);
            let drag = egui::DragValue::new(&mut settings.appraise_min_weight_kg).range(0.0..=MAX_APPRAISE_WEIGHT_KG).suffix(" kg");
            ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
        ui.add_space(GROUP_GAP);
        widgets::caption(ui, "Limits");
        widgets::setting_hint(ui, "C$ cap", Some("The most C$ one run may spend. It stops before an appraisal that would go over."), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_cap, normal.appraise_cap);
            let drag = egui::DragValue::new(&mut settings.appraise_cap).range(MIN_APPRAISE_CAP..=MAX_APPRAISE_CAP).suffix(" C$");
            ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
        widgets::setting_hint(ui, "Most tries", Some("The most appraisals one run may pay for. 0 is no limit: only the C$ cap stops it then."), |ui| {
            widgets::reset_icon(ui, &mut settings.appraise_max_tries, normal.appraise_max_tries);
            let drag = egui::DragValue::new(&mut settings.appraise_max_tries).range(MIN_APPRAISE_TRIES..=MAX_APPRAISE_TRIES).custom_formatter(|tries, _| {
                if tries == 0.0 { "No limit".to_string() } else { format!("{tries:.0}") }
            });
            ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
    });
}

/// The known mutations as tick boxes, a few per row.
fn mutations(ui: &mut Ui, settings: &mut Settings) {
    let mut picked = settings.appraise_mutations.clone();
    egui::Grid::new("appraise-mutations").num_columns(MUTATION_COLUMNS).spacing([12.0, 2.0]).show(ui, |ui| {
        for (index, mutation) in crate::appraise::MUTATIONS.iter().enumerate() {
            let mut on = picked.iter().any(|name| name.eq_ignore_ascii_case(mutation));
            if ui.checkbox(&mut on, *mutation).changed() {
                picked.retain(|name| !name.eq_ignore_ascii_case(mutation));
                if on {
                    picked.push((*mutation).to_string());
                }
            }
            if (index + 1) % MUTATION_COLUMNS == 0 {
                ui.end_row();
            }
        }
    });
    if picked != settings.appraise_mutations {
        settings.appraise_mutations = picked;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_shows_the_mode_switch_its_rules_and_stop_while_running() {
        let mut settings = Settings { auto_appraise: true, ..Settings::default() };
        let idle = crate::ui::headless_text(|ui| {
            show(ui, &mut settings, AppraiseView { note: Some("Join Fisch before appraising"), ..AppraiseView::default() });
        });
        for part in ["Appraise mode ON", "F1 starts and stops", "Albino", "Shrouded", "Other mutations", "Shiny", "Sparkling", "Weight at least", "C$ cap", "Most tries", "Join Fisch before appraising"] {
            assert!(idle.contains(part), "{part}: {idle}");
        }
        assert!(!idle.contains("Start appraising"), "F1 starts it, no Start button: {idle}");
        assert!(idle.contains("Tick a mutation"), "no rule yet: {idle}");
        let running = AppraiseView { running: true, status: Some("Appraising \u{b7} 2 tries \u{b7} 278 C$ spent"), ..AppraiseView::default() };
        let busy = crate::ui::headless_text(|ui| {
            show(ui, &mut settings, running);
        });
        assert!(busy.contains("278 C$ spent"), "{busy}");
        let mut off = Settings::default();
        let text = crate::ui::headless_text(|ui| {
            show(ui, &mut off, AppraiseView::default());
        });
        assert!(text.contains("Appraise mode OFF"), "{text}");
        assert_eq!(settings, Settings { auto_appraise: true, ..Settings::default() }, "drawing changes nothing");
    }
}
