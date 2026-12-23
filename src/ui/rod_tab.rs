// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Rod tab: the rod profiles, the rod swapper and auto rod recharge.

use super::settings_tab::{SECTION_GAP, fold, rod_profiles, rod_profiles_summary, rod_swap, rod_swap_summary};
use super::settings_tab::FIELD_WIDTH;
use super::widgets;
use crate::settings::{MAX_RECHARGE_BELOW, MIN_RECHARGE_BELOW, Settings};
use crate::worker::TestRun;
use eframe::egui::{self, Ui};

/// The tab; returns a test run when one of the test buttons was pressed.
pub fn show(ui: &mut Ui, settings: &mut Settings, owned_rods: &[String]) -> Option<TestRun> {
    let mut run = None;
    egui::ScrollArea::vertical().id_salt("rod").auto_shrink([false, false]).show(ui, |ui| {
        let mut open = settings.sections_open;
        let summary = rod_profiles_summary(settings);
        fold(ui, "Rod profiles", &summary, &mut open.rod_profiles, |ui| rod_profiles(ui, settings, owned_rods));
        let summary = rod_swap_summary(settings);
        fold(ui, "Rod swapper", &summary, &mut open.rod_swap, |ui| rod_swap(ui, settings, owned_rods));
        let summary = recharge_summary(settings);
        fold(ui, "Auto rod recharge", &summary, &mut open.recharge, |ui| recharge(ui, settings));
        fold(ui, "Test now", "\u{b7} without fishing", &mut open.tests, |ui| run = tests(ui, settings, owned_rods));
        if open != settings.sections_open {
            settings.sections_open = open;
        }
        ui.add_space(SECTION_GAP);
    });
    run
}

/// Buttons that run one chore at once with the macro stopped: Roblox must be the window right behind this one.
fn tests(ui: &mut Ui, settings: &Settings, owned_rods: &[String]) -> Option<TestRun> {
    let id = egui::Id::NULL.with("test-rod");
    let mut rod = ui.ctx().data(|d| d.get_temp::<String>(id)).unwrap_or_default();
    let picked = rod.clone();
    let choices = super::rod_icons::choices("Pick a rod", owned_rods, &picked);
    let mut run = None;
    let size = egui::vec2(110.0, widgets::CONTROL_HEIGHT);
    let quiet = |label| widgets::ButtonSpec { label, emphasis: widgets::Emphasis::Quiet, size };
    widgets::setting_hint(ui, "Rod swap", Some("Equips the picked rod through the Equipment Bag, the way the swapper does."), |ui| {
        if widgets::button(ui, &quiet("Swap now")).clicked() {
            run = Some(TestRun::RodSwap(rod.clone()));
        }
        super::choice_picker::field(ui, id, &rod, &choices, 170.0);
    });
    super::choice_picker::list_or_typed(ui, id, &mut rod, &choices);
    ui.ctx().data_mut(|d| d.insert_temp(id, rod));
    widgets::setting_hint(ui, "Rod recharge", Some("Uses one plain Enchant Relic on the rod in hand (5% Power)."), |ui| {
        if widgets::button(ui, &quiet("Recharge once")).clicked() {
            run = Some(TestRun::Recharge);
        }
    });
    let totem = settings.totems.iter().map(|rule| rule.name.trim()).find(|name| !name.is_empty()).unwrap_or("no totem rule yet").to_string();
    widgets::setting_hint(ui, "Totem", Some(&format!("Uses the first totem rule's totem: {totem}.")), |ui| {
        if widgets::button(ui, &quiet("Use totem")).clicked() {
            run = Some(TestRun::Totem);
        }
    });
    widgets::caption(ui, "Enchant and Appraise have their own start buttons. F1 stops a test.");
    run
}

fn recharge_summary(settings: &Settings) -> String {
    if settings.auto_recharge { format!("\u{b7} On \u{b7} below {}%", settings.recharge_below) } else { "\u{b7} Off".into() }
}

/// Owner build: refills the rod's Power with plain Enchant Relics between catches.
fn recharge(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let hint = "Between catches, refills the rod's Power with plain Enchant Relics (5% each) when it is below the level. \
                Needs the Enchant Anywhere gamepass and a plain Enchant Relic showing in the inventory (G). Mutated relics are never used.";
    widgets::setting_hint(ui, "Auto rod recharge", Some(hint), |ui| {
        widgets::reset_icon(ui, &mut settings.auto_recharge, normal.auto_recharge);
        widgets::switch(ui, &mut settings.auto_recharge);
    });
    widgets::setting_hint(ui, "Keep Power at", Some("Refills when the Power drops below this, up to it again."), |ui| {
        widgets::reset_icon(ui, &mut settings.recharge_below, normal.recharge_below);
        let drag = egui::DragValue::new(&mut settings.recharge_below).range(MIN_RECHARGE_BELOW..=MAX_RECHARGE_BELOW).suffix("%");
        ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2};

    fn frame(ctx: &egui::Context, settings: &mut Settings, rods: &[String], events: Vec<Event>) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(560.0, 900.0))), events, ..RawInput::default() };
        let _ = ctx.run_ui(input, |ui| {
            show(ui, settings, rods);
        });
    }

    fn click(at: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Default::default() },
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Default::default() },
        ]
    }

    #[test]
    fn a_rod_is_picked_from_the_rule_list() {
        let ctx = egui::Context::default();
        super::super::theme::apply(&ctx);
        let mut rods: Vec<String> = (0..20).map(|i| format!("Filler Rod {i:02}")).collect();
        rods.extend(["Carrot Rod", "Castbound", "Noiseform"].iter().map(|s| s.to_string()));
        let mut settings = Settings::default();
        settings.sections_open.rod_swap = true;
        settings.sections_open.rod_profiles = false;
        settings.rod_rules = vec![crate::settings::RodRule::default()];
        for _ in 0..3 {
            frame(&ctx, &mut settings, &rods, vec![]);
        }
        // The rule's rod field, at the right of the "Rule 1" row.
        frame(&ctx, &mut settings, &rods, click(Pos2::new(387.0, 118.0)));
        for _ in 0..30 {
            frame(&ctx, &mut settings, &rods, vec![]);
        }
        // The list's rows, 24 px high and as wide as the tab.
        let rows: Vec<Rect> = ctx.viewport(|v| {
            v.prev_pass.widgets.layers().flat_map(|(_, r)| r.iter()).filter(|r| (r.rect.height() - 24.0).abs() < 0.5 && r.rect.width() > 400.0).map(|r| r.rect).collect()
        });
        let list = rows[0].union(rows[3]);
        for _ in 0..10 {
            frame(&ctx, &mut settings, &rods, vec![Event::PointerMoved(list.center()), Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, -5.0), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]);
        }
        for _ in 0..30 {
            frame(&ctx, &mut settings, &rods, vec![Event::PointerMoved(list.center())]);
        }
        // The wheel scrolled the list well down; its bottom shown row is picked.
        let shown: Vec<Rect> = ctx.viewport(|v| {
            v.prev_pass.widgets.layers().flat_map(|(_, r)| r.iter()).filter(|r| (r.rect.height() - 24.0).abs() < 0.5 && r.rect.width() > 400.0 && list.contains(r.rect.center())).map(|r| r.rect).collect()
        });
        let last = *shown.iter().max_by(|a, b| a.center().y.total_cmp(&b.center().y)).unwrap();
        frame(&ctx, &mut settings, &rods, click(last.center()));
        frame(&ctx, &mut settings, &rods, vec![]);
        let picked = &settings.rod_rules[0].rod;
        let place = super::super::rod_icons::choices("Pick a rod", &rods, "").iter().position(|rod| rod == picked);
        assert!(place.is_some_and(|place| place > 10), "{picked:?} at {place:?}");
    }

    #[test]
    fn typing_searches_the_rod_list_and_enter_takes_the_first_fit() {
        let ctx = egui::Context::default();
        super::super::theme::apply(&ctx);
        let rods: Vec<String> = ["Carrot Rod", "Castbound", "Noiseform", "Seraphic Rod"].iter().map(|s| s.to_string()).collect();
        let mut settings = Settings::default();
        settings.sections_open.rod_swap = true;
        settings.sections_open.rod_profiles = false;
        settings.rod_rules = vec![crate::settings::RodRule::default()];
        for _ in 0..3 {
            frame(&ctx, &mut settings, &rods, vec![]);
        }
        frame(&ctx, &mut settings, &rods, click(Pos2::new(387.0, 118.0)));
        frame(&ctx, &mut settings, &rods, vec![]);
        frame(&ctx, &mut settings, &rods, vec![Event::Text("noise form".into())]);
        frame(&ctx, &mut settings, &rods, vec![]);
        let enter = Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        frame(&ctx, &mut settings, &rods, vec![enter]);
        frame(&ctx, &mut settings, &rods, vec![]);
        assert_eq!(settings.rod_rules[0].rod, "Noiseform");
    }
}
