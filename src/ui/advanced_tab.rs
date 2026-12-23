// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Advanced tab: the offsets source and the cast, shake and reel tuning numbers of the active config.
//! It only edits the `Settings` it is given; the window saves and applies them.

use super::settings_tab::{Field, millis, number};
use super::widgets;
use crate::settings::{
    ConfigName, MAX_ACTION_DELAY_MS, MAX_CAST_TIMEOUT_MS, MAX_DELAY_MS, MAX_EDGE_MARGIN, MAX_LATENCY_MS, MAX_PERCENT,
    MAX_SHAKE_INTERVAL_MS, MIN_CAST_TIMEOUT_MS, MIN_COMPLETION_THRESHOLD, MIN_SHAKE_INTERVAL_MS, Settings,
};
use eframe::egui::{self, Ui};

const SECTION_GAP: f32 = 8.0;

pub fn show(ui: &mut Ui, settings: &mut Settings) {
    egui::ScrollArea::vertical().id_salt("advanced").auto_shrink([false, false]).show(ui, |ui| {
        let normal = settings.active.normal();
        let defaults = Settings::default();
        let (title, config) = match settings.active {
            ConfigName::Dynamic => ("Dynamic config", &mut settings.dynamic),
            ConfigName::Precise => ("Precise config", &mut settings.precise),
        };
        widgets::caption_hint(ui, &format!("{title}: cast"), "These apply to the active config. The defaults suit most setups.");
        widgets::setting(ui, "Cast timeout", |ui| {
            let field = Field { range: MIN_CAST_TIMEOUT_MS..=MAX_CAST_TIMEOUT_MS, speed: 100.0, unit: " ms" };
            widgets::reset_icon(ui, &mut config.cast_timeout_ms, normal.cast_timeout_ms);
            number(ui, &mut config.cast_timeout_ms, field);
        });
        widgets::setting(ui, "Delay before cast", |ui| {
            widgets::reset_icon(ui, &mut config.pre_cast_delay_ms, normal.pre_cast_delay_ms);
            number(ui, &mut config.pre_cast_delay_ms, millis(MAX_DELAY_MS));
        });
        widgets::setting(ui, "Delay after cast", |ui| {
            widgets::reset_icon(ui, &mut config.post_cast_delay_ms, normal.post_cast_delay_ms);
            number(ui, &mut config.post_cast_delay_ms, millis(MAX_DELAY_MS));
        });
        section(ui, "Shake");
        widgets::setting(ui, "Shake interval", |ui| {
            let field = Field { range: MIN_SHAKE_INTERVAL_MS..=MAX_SHAKE_INTERVAL_MS, speed: 1.0, unit: " ms" };
            widgets::reset_icon(ui, &mut config.shake_interval_ms, normal.shake_interval_ms);
            number(ui, &mut config.shake_interval_ms, field);
        });
        section(ui, "Reel");
        widgets::setting(ui, "Action delay", |ui| {
            widgets::reset_icon(ui, &mut config.fishing_action_delay_ms, normal.fishing_action_delay_ms);
            number(ui, &mut config.fishing_action_delay_ms, millis(MAX_ACTION_DELAY_MS));
        });
        widgets::setting(ui, "Completion threshold", |ui| {
            let field = Field { range: MIN_COMPLETION_THRESHOLD..=MAX_PERCENT, speed: 0.1, unit: " %" };
            widgets::reset_icon(ui, &mut config.completion_threshold, normal.completion_threshold);
            number(ui, &mut config.completion_threshold, field);
        });
        widgets::setting(ui, "Aggressiveness", |ui| {
            let field = Field { range: 0.0..=1.0, speed: 0.01, unit: "" };
            widgets::reset_icon(ui, &mut config.reel.aggressiveness, normal.reel.aggressiveness);
            number(ui, &mut config.reel.aggressiveness, field);
        });
        widgets::setting(ui, "Latency compensation", |ui| {
            let field = Field { range: 0..=MAX_LATENCY_MS, speed: 1.0, unit: " ms" };
            widgets::reset_icon(ui, &mut config.reel.latency_ms, normal.reel.latency_ms);
            number(ui, &mut config.reel.latency_ms, field);
        });
        widgets::setting(ui, "Edge margin", |ui| {
            let field = Field { range: 0.0..=MAX_EDGE_MARGIN, speed: 0.005, unit: "" };
            widgets::reset_icon(ui, &mut config.reel.edge_margin, normal.reel.edge_margin);
            number(ui, &mut config.reel.edge_margin, field);
        });
        section(ui, "Offsets");
        widgets::setting(ui, "Custom offsets URL", |ui| {
            widgets::reset_icon(ui, &mut settings.offsets_custom_url, defaults.offsets_custom_url.clone());
            let field = egui::TextEdit::singleline(&mut settings.offsets_custom_url).desired_width(widgets::row_field_width(ui));
            ui.add(field.hint_text("off"));
        });
        let hint = "Where the game's memory offsets come from. Keep it on: it has the newest Roblox builds first.";
        widgets::setting_hint(ui, "Use OpenMacro offsets", Some(hint), |ui| {
            widgets::reset_icon(ui, &mut settings.offsets_openmacro, defaults.offsets_openmacro);
            widgets::switch(ui, &mut settings.offsets_openmacro);
        });
        let hint = "When no site has offsets for this Roblox, Lurebound looks for them itself. It only reads memory.";
        widgets::setting_hint(ui, "Find offsets itself", Some(hint), |ui| {
            widgets::reset_icon(ui, &mut settings.offset_finder, defaults.offset_finder);
            widgets::switch(ui, &mut settings.offset_finder);
        });
    });
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(SECTION_GAP);
    widgets::hairline(ui);
    ui.add_space(SECTION_GAP / 2.0);
    widgets::caption(ui, title);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_default_settings_when_the_advanced_tab_is_laid_out_then_it_draws_and_changes_nothing() {
        let mut settings = Settings::default();
        crate::ui::draw_headless(&egui::Context::default(), |ui| show(ui, &mut settings));
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn given_default_settings_when_the_advanced_tab_is_laid_out_then_hints_are_not_standalone_labels() {
        let mut settings = Settings::default();
        let text = crate::ui::headless_text(|ui| show(ui, &mut settings));
        assert!(!text.contains("The defaults suit most setups") && !text.contains("Leave off unless"));
    }
}
