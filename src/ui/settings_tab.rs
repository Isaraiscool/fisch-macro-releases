// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Settings tab: the active config's values, the hotkeys and always on top.
//! It only edits the `Settings` it is given; the window saves and applies them.

use super::widgets;
use crate::discord;
use crate::settings::{
    CastMode, Config, ConfigName, FunctionKey, MAX_PERCENT, MAX_RARE_CHANCE, MAX_HARPOON_LEAD_MS,
    MAX_HARPOON_REST_MS, MAX_HARPOON_TRAVEL_MS, MAX_TOTEM_EVERY_MIN, MIN_CAST_POWER, MIN_RARE_CHANCE, MIN_HARPOON_REST_MS, MIN_TOTEM_EVERY_MIN, Settings,
    Mode, ShakeMode,
};
use crate::harpoon::RARITIES;
use eframe::egui::{self, Ui};
use std::ops::RangeInclusive;

pub(super) const FIELD_WIDTH: f32 = 84.0;
const RESET_BUTTON_WIDTH: f32 = 80.0;
pub(super) const RESET_ALL_WIDTH: f32 = 130.0;
pub(super) const SECTION_GAP: f32 = 8.0;
/// The width of the label in front of a picker, so the pickers line up.
const PICKER_LABEL_WIDTH: f32 = 52.0;
pub(super) const TOTEM_FIELD_WIDTH: f32 = 150.0;
const TOTEM_PICKER_WIDTH: f32 = 190.0;
/// The Attacks choices of a rod profile are longer words than the other three-way choices.
const ATTACKS_WIDTH: f32 = 240.0;
const RARE_FIELD_WIDTH: f32 = 110.0;
const TEST_BUTTON_WIDTH: f32 = 84.0;
const USER_ID_MAX_DIGITS: usize = 20;
const KEYS: [FunctionKey; 12] = [
    FunctionKey::F1,
    FunctionKey::F2,
    FunctionKey::F3,
    FunctionKey::F4,
    FunctionKey::F5,
    FunctionKey::F6,
    FunctionKey::F7,
    FunctionKey::F8,
    FunctionKey::F9,
    FunctionKey::F10,
    FunctionKey::F11,
    FunctionKey::F12,
];

/// A click in the Settings tab that the window acts on after the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    /// Send a test message to the Discord webhook.
    TestDiscord,
}

/// The tab. Auto appraise and the rods have their own tabs.
pub fn show(ui: &mut Ui, settings: &mut Settings) -> Option<SettingsAction> {
    let mut action = None;
    let scrolled = egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
        // The Settings page reads a little larger than the other tabs.
        for (style, size) in [(egui::TextStyle::Body, super::theme::BODY + 1.0), (egui::TextStyle::Button, super::theme::BODY + 1.0), (egui::TextStyle::Small, super::theme::SMALL + 0.5)] {
            ui.style_mut().text_styles.insert(style, super::theme::regular(size));
        }
        let summary = fishing_summary(settings);
        let mut open = settings.sections_open;
        fold(ui, "Fishing", &summary, &mut open.fishing, |ui| {
            let normal = Settings::default();
            widgets::setting(ui, "Mode", |ui| {
                widgets::reset_icon(ui, &mut settings.mode, normal.mode);
                widgets::segmented(ui, &mut settings.mode, &[(Mode::Rod, "Rod fishing"), (Mode::Harpoon, "Harpoon"), (Mode::Proactive, "Proactive")]);
            });
            if settings.mode == Mode::Harpoon {
                harpoon(ui, settings);
                return;
            }
            let normal = settings.active.normal();
            let config = match settings.active {
                ConfigName::Dynamic => &mut settings.dynamic,
                ConfigName::Precise => &mut settings.precise,
            };
            cast(ui, config, &normal);
            shake(ui, config);
            reel(ui, config, &normal);
        });
        let summary = extras_summary(settings);
        fold(ui, "Extras", &summary, &mut open.aquarium, |ui| extras(ui, settings));
        let summary = totem_summary(settings);
        fold(ui, "Totem", &summary, &mut open.totem, |ui| totem(ui, settings));
        let summary = alerts_summary(settings);
        fold(ui, "Alerts", &summary, &mut open.alerts, |ui| action = discord_section(ui, settings));
        let summary = app_summary(settings);
        fold(ui, "Keys and window", &summary, &mut open.app, |ui| app(ui, settings));
        let summary = tools_summary(settings);
        fold(ui, "Logs and performance", &summary, &mut open.tools, |ui| tools(ui, settings));
        if open != settings.sections_open {
            settings.sections_open = open;
        }
        ui.add_space(SECTION_GAP);
        reset_everything(ui, settings);
    });
    // How much taller the page is than its view: the window grows by this much to show all of it.
    let missing = scrolled.content_size.y - scrolled.inner_rect.height();
    ui.ctx().data_mut(|data| data.insert_temp(missing_height_id(), missing));
    action
}

fn missing_height_id() -> egui::Id {
    egui::Id::NULL.with("settings-missing-height")
}

/// How much taller the Settings page drawn last was than its view, in points (negative when it had room left).
pub(super) fn missing_height(ctx: &egui::Context) -> Option<f32> {
    ctx.data(|data| data.get_temp(missing_height_id()))
}

/// "Reset everything" and, after a click, a warning with the button that does it.
fn reset_everything(ui: &mut Ui, settings: &mut Settings) {
    let asking_id = ui.scope_id().with("reset-all-asking");
    let mut asking = ui.data(|data| data.get_temp::<bool>(asking_id)).unwrap_or(false);
    let size = egui::Vec2::new(RESET_BUTTON_WIDTH, widgets::CONTROL_HEIGHT);
    if asking {
        widgets::warning(ui, "Put every setting back to normal? Your configs, keys, totem, aquarium, harpoon and Discord settings (the webhook too) are lost. This can't be undone.");
        ui.horizontal(|ui| {
            if widgets::button(ui, &widgets::ButtonSpec { label: "Reset", emphasis: widgets::Emphasis::Primary, size }).clicked() {
                settings.reset_all();
                asking = false;
            }
            if widgets::button(ui, &widgets::ButtonSpec { label: "Cancel", emphasis: widgets::Emphasis::Quiet, size }).clicked() {
                asking = false;
            }
        });
    } else if widgets::button(ui, &widgets::ButtonSpec { label: "Reset everything", emphasis: widgets::Emphasis::Quiet, size: egui::Vec2::new(RESET_ALL_WIDTH, widgets::CONTROL_HEIGHT) }).clicked() {
        asking = true;
    }
    ui.data_mut(|data| data.insert_temp(asking_id, asking));
}

/// A fold-out section. The header shows `summary` in weak text; `open` is kept in the settings.
pub(super) fn fold(ui: &mut Ui, title: &str, summary: &str, open: &mut bool, add_body: impl FnOnce(&mut Ui)) {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    job.append(title, 0.0, egui::TextFormat::simple(font.clone(), ui.visuals().strong_text_color()));
    let weak = egui::TextFormat::simple(font, ui.visuals().weak_text_color());
    job.append(&format!("  {summary}"), 0.0, weak);
    let id = ui.make_persistent_id(("settings-section", title));
    let response = egui::CollapsingHeader::new(job).id_salt(id).open(Some(*open)).show(ui, |ui| {
        ui.add_space(SECTION_GAP / 2.0);
        add_body(ui);
        ui.add_space(SECTION_GAP);
    });
    if response.header_response.clicked() {
        *open = !*open;
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn fishing_summary(settings: &Settings) -> String {
    if settings.mode == Mode::Harpoon {
        return harpoon_summary(settings);
    }
    let (name, config) = match settings.active {
        ConfigName::Dynamic => ("Dynamic config", &settings.dynamic),
        ConfigName::Precise => ("Precise config", &settings.precise),
    };
    let cast = match config.cast_mode {
        CastMode::Short => "Short cast",
        CastMode::Perfect => "Perfect cast",
        CastMode::Custom => "Custom cast",
    };
    format!("\u{b7} {name} \u{b7} {cast}")
}

fn totem_summary(settings: &Settings) -> String {
    let names: Vec<&str> = settings.totems.iter().map(|rule| rule.name.trim()).filter(|name| !name.is_empty()).collect();
    match (settings.auto_totem, names.as_slice()) {
        (true, []) | (false, _) => format!("\u{b7} {}", on_off(false)),
        (true, [one]) => format!("\u{b7} On \u{b7} {one}"),
        (true, [first, rest @ ..]) => format!("\u{b7} On \u{b7} {first} +{}", rest.len()),
    }
}

/// What a change to the totem list asks for.
enum TotemEdit {
    Up(usize),
    Down(usize),
    Remove(usize),
}

fn totem(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let hint = "Uses your totems between catches. When two are ready, the higher one goes first. Put them on your hotbar first.";
    widgets::setting_hint(ui, "Auto totem", Some(hint), |ui| {
        widgets::reset_icon(ui, &mut settings.auto_totem, normal.auto_totem);
        widgets::switch(ui, &mut settings.auto_totem);
    });
    let count = settings.totems.len();
    let mut edit = None;
    for (index, rule) in settings.totems.iter_mut().enumerate() {
        ui.add_space(4.0);
        widgets::hairline(ui);
        ui.add_space(4.0);
        if let Some(asked) = totem_rule(ui, index, count, rule) {
            edit = Some(asked);
        }
    }
    if edit.is_some() {
        // An open list belongs to its row number, so lists close when rows move or go.
        (0..count).for_each(|index| {
            super::totem_picker::close(ui.ctx(), totem_rule_id(index));
            super::choice_picker::close(ui.ctx(), totem_rule_id(index).with("weather"));
        });
    }
    match edit {
        Some(TotemEdit::Up(index)) if index > 0 => settings.totems.swap(index, index - 1),
        Some(TotemEdit::Down(index)) if index + 1 < count => settings.totems.swap(index, index + 1),
        Some(TotemEdit::Remove(index)) => {
            settings.totems.remove(index);
        }
        _ => {}
    }
    ui.add_space(6.0);
    if count < crate::settings::MAX_TOTEMS {
        let size = egui::Vec2::new(RESET_ALL_WIDTH, widgets::CONTROL_HEIGHT);
        let spec = widgets::ButtonSpec { label: "Add a totem", emphasis: widgets::Emphasis::Quiet, size };
        if widgets::button(ui, &spec).clicked() {
            settings.totems.push(crate::settings::TotemRule::default());
        }
    }
    ui.add_space(4.0);
    let every_hint = "For a totem set to \"when it ends\" whose effect the macro cannot see, it is used this often.";
    widgets::setting_hint(ui, "Otherwise every", Some(every_hint), |ui| {
        widgets::reset_icon(ui, &mut settings.totem_every_min, normal.totem_every_min);
        let drag = egui::DragValue::new(&mut settings.totem_every_min).range(MIN_TOTEM_EVERY_MIN..=MAX_TOTEM_EVERY_MIN).suffix(" min");
        ui.add(drag);
    });
    if settings.auto_totem && settings.totems.iter().all(|rule| rule.name.trim().is_empty()) {
        widgets::warning(ui, "Add a totem and pick it from the list.");
    }
}

fn totem_rule_id(index: usize) -> egui::Id {
    egui::Id::NULL.with(("totem-rule", index))
}

/// The weathers a totem can be held back in, from the Fisch wiki. The first stands for no weather rule.
const WEATHERS: [&str; 16] = [
    "Any weather", "Clear", "Foggy", "Windy", "Rain", "Stormy", "Eclipse", "Rainbow", "Aurora Borealis", "Starfall",
    "Tropical Squall", "Raging Squall", "Frost Moon", "Tropical Sun", "Jack-o-Moon", "Northstar Borealis",
];

/// One totem of the list: its picker, the buttons to move or remove it, and its conditions.
fn totem_rule(ui: &mut Ui, index: usize, count: usize, rule: &mut crate::settings::TotemRule) -> Option<TotemEdit> {
    use super::totem_picker::{self, Mini};
    use crate::settings::TimeOfDay;
    let id = totem_rule_id(index);
    let mut edit = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("Totem {}", index + 1)).color(super::theme::text()));
        totem_picker::toggle(ui, id);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if totem_picker::mini_button(ui, Mini::Remove, true).clicked() {
                edit = Some(TotemEdit::Remove(index));
            }
            if totem_picker::mini_button(ui, Mini::Down, index + 1 < count).clicked() {
                edit = Some(TotemEdit::Down(index));
            }
            if totem_picker::mini_button(ui, Mini::Up, index > 0).clicked() {
                edit = Some(TotemEdit::Up(index));
            }
            totem_picker::field(ui, id, &rule.name, TOTEM_PICKER_WIDTH);
        });
    });
    totem_picker::list(ui, id, &mut rule.name);
    let normal = crate::settings::TotemRule::default();
    widgets::setting(ui, "Time", |ui| {
        widgets::reset_icon(ui, &mut rule.time, normal.time);
        ui.allocate_ui(egui::Vec2::new(TOTEM_PICKER_WIDTH, widgets::CONTROL_HEIGHT), |ui| {
            widgets::segmented(ui, &mut rule.time, &[(TimeOfDay::Any, "Any"), (TimeOfDay::Day, "Day"), (TimeOfDay::Night, "Night")]);
        });
    });
    let weather_id = id.with("weather");
    widgets::setting_hint(ui, "Skip if weather is", Some("Not used while the weather is this one. Any weather: no weather rule."), |ui| {
        widgets::reset_icon(ui, &mut rule.not_weather, normal.not_weather.clone());
        super::choice_picker::field(ui, weather_id, &rule.not_weather, &WEATHERS, TOTEM_FIELD_WIDTH);
    });
    super::choice_picker::list(ui, weather_id, &mut rule.not_weather, &WEATHERS);
    let every = "Slide it, or click the number and type the minutes. Auto (0) uses it again when its weather, time or event ends.";
    widgets::setting_hint(ui, "Use every", Some(every), |ui| {
        widgets::reset_icon(ui, &mut rule.every_min, normal.every_min);
        let slider = egui::Slider::new(&mut rule.every_min, 0..=MAX_TOTEM_EVERY_MIN)
            .custom_formatter(|value, _| if value < 1.0 { "Auto".into() } else { format!("{value:.0} min") })
            // Typed text: a number of minutes ("30" or "30 min"), or "auto" for 0.
            .custom_parser(|text| {
                let text = text.trim().to_lowercase();
                if text.starts_with("auto") {
                    return Some(0.0);
                }
                text.trim_end_matches("min").trim().parse::<f64>().ok()
            });
        widgets::slider(ui, slider);
        if (1..MIN_TOTEM_EVERY_MIN).contains(&rule.every_min) {
            rule.every_min = MIN_TOTEM_EVERY_MIN;
        }
    });
    widgets::setting(ui, "Skip during events", |ui| {
        widgets::reset_icon(ui, &mut rule.skip_events, normal.skip_events);
        widgets::switch(ui, &mut rule.skip_events);
    });
    edit
}

pub(super) fn rod_swap_summary(settings: &Settings) -> String {
    let rules = settings.rod_rules.iter().filter(|rule| !rule.rod.trim().is_empty()).count();
    match (settings.rod_swap, rules) {
        (false, _) | (true, 0) => format!("\u{b7} {}", on_off(false)),
        (true, 1) => "\u{b7} On \u{b7} 1 rule".into(),
        (true, n) => format!("\u{b7} On \u{b7} {n} rules"),
    }
}

pub(super) fn rod_profiles_summary(settings: &Settings) -> String {
    match settings.rod_profiles.iter().filter(|profile| !profile.rod.trim().is_empty()).count() {
        0 => "\u{b7} None".into(),
        1 => "\u{b7} 1 profile".into(),
        n => format!("\u{b7} {n} profiles"),
    }
}

fn rod_profile_id(index: usize) -> egui::Id {
    egui::Id::NULL.with(("rod-profile", index))
}

/// What the Attacks choices do, in a player's words.
const ATTACKS_HINT: &str = "Dodge all: the bar moves away from every attack it can escape. Only deadly: it dodges \
every boss attack (swords, arrows and spears) and takes falling stars, which cost almost nothing. Ignore: the bar never leaves the fish for an attack.";

/// Reel settings per rod: a list of profiles, each with its rod, Perfect catch and Attacks.
pub(super) fn rod_profiles(ui: &mut Ui, settings: &mut Settings, owned_rods: &[String]) {
    use super::totem_picker::{self, Mini};
    use crate::reel::AttackMode;
    let count = settings.rod_profiles.len();
    let mut removed = None;
    for (index, profile) in settings.rod_profiles.iter_mut().enumerate() {
        ui.add_space(4.0);
        widgets::hairline(ui);
        ui.add_space(4.0);
        let id = rod_profile_id(index);
        let choices = super::rod_icons::choices(NO_ROD, owned_rods, &profile.rod);
        let mut rod = profile.rod.clone();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Profile {}", index + 1)).color(super::theme::text()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if totem_picker::mini_button(ui, Mini::Remove, true).clicked() {
                    removed = Some(index);
                }
                super::choice_picker::field(ui, id, &rod, &choices, TOTEM_PICKER_WIDTH);
            });
        });
        super::choice_picker::list_or_typed(ui, id, &mut rod, &choices);
        profile.rod = rod;
        let perfect = "Used while this rod is in your hand. Config: as the Perfect catch switch of the Fishing section. On or Off: always, with this rod.";
        widgets::setting_hint(ui, "Perfect catch", Some(perfect), |ui| {
            ui.allocate_ui(egui::Vec2::new(TOTEM_PICKER_WIDTH, widgets::CONTROL_HEIGHT), |ui| {
                widgets::segmented(ui, &mut profile.perfect_catch, &[(None, "Config"), (Some(true), "On"), (Some(false), "Off")]);
            });
        });
        widgets::setting_hint(ui, "Attacks", Some(ATTACKS_HINT), |ui| {
            ui.allocate_ui(egui::Vec2::new(ATTACKS_WIDTH, widgets::CONTROL_HEIGHT), |ui| {
                let options = [(AttackMode::DodgeAll, "Dodge all"), (AttackMode::OnlyDeadly, "Only deadly"), (AttackMode::Ignore, "Ignore")];
                widgets::segmented(ui, &mut profile.attacks, &options);
            });
        });
    }
    if let Some(index) = removed {
        // An open list belongs to its row number, so lists close when rows go.
        for index in 0..count {
            super::choice_picker::close(ui.ctx(), rod_profile_id(index));
        }
        settings.rod_profiles.remove(index);
    }
    ui.add_space(6.0);
    if count < crate::settings::MAX_ROD_PROFILES {
        let size = egui::Vec2::new(RESET_ALL_WIDTH, widgets::CONTROL_HEIGHT);
        let spec = widgets::ButtonSpec { label: "Add a profile", emphasis: widgets::Emphasis::Quiet, size };
        if widgets::button(ui, &spec).clicked() {
            settings.rod_profiles.push(crate::settings::RodProfile::default());
        }
    }
}

/// The rod swapper: its switch and its rules, each with buttons to move or remove it.
pub(super) fn rod_swap(ui: &mut Ui, settings: &mut Settings, owned_rods: &[String]) {
    let normal = Settings::default();
    let hint = "Swaps your rod through the Equipment Bag between catches. The first rule that holds picks the rod; rules with an Every time take turns. Put the Equipment Bag on your hotbar first.";
    widgets::setting_hint(ui, "Rod swapper", Some(hint), |ui| {
        widgets::reset_icon(ui, &mut settings.rod_swap, normal.rod_swap);
        widgets::switch(ui, &mut settings.rod_swap);
    });
    let count = settings.rod_rules.len();
    let mut edit = None;
    for (index, rule) in settings.rod_rules.iter_mut().enumerate() {
        ui.add_space(4.0);
        widgets::hairline(ui);
        ui.add_space(4.0);
        if let Some(asked) = rod_rule(ui, index, count, rule, owned_rods) {
            edit = Some(asked);
        }
    }
    if edit.is_some() {
        // An open list belongs to its row number, so lists close when rows move or go.
        for index in 0..count {
            super::choice_picker::close(ui.ctx(), rod_rule_id(index));
            super::choice_picker::close(ui.ctx(), rod_rule_id(index).with("weather"));
        }
    }
    match edit {
        Some(TotemEdit::Up(index)) if index > 0 => settings.rod_rules.swap(index, index - 1),
        Some(TotemEdit::Down(index)) if index + 1 < count => settings.rod_rules.swap(index, index + 1),
        Some(TotemEdit::Remove(index)) => {
            settings.rod_rules.remove(index);
        }
        _ => {}
    }
    ui.add_space(6.0);
    if count < crate::settings::MAX_ROD_RULES {
        let size = egui::Vec2::new(RESET_ALL_WIDTH, widgets::CONTROL_HEIGHT);
        let spec = widgets::ButtonSpec { label: "Add a rule", emphasis: widgets::Emphasis::Quiet, size };
        if widgets::button(ui, &spec).clicked() {
            settings.rod_rules.push(crate::settings::RodRule::default());
        }
    }
    if settings.rod_swap && settings.rod_rules.iter().all(|rule| rule.rod.trim().is_empty()) {
        widgets::warning(ui, "Add a rule and pick its rod.");
    }
}

fn rod_rule_id(index: usize) -> egui::Id {
    egui::Id::NULL.with(("rod-rule", index))
}

/// The rod picker's first choice, which stands for no rod.
const NO_ROD: &str = "Pick a rod";

/// One rule of the rod swapper: its rod, the buttons to move or remove it, and its conditions.
fn rod_rule(ui: &mut Ui, index: usize, count: usize, rule: &mut crate::settings::RodRule, owned_rods: &[String]) -> Option<TotemEdit> {
    use super::totem_picker::{self, Mini};
    use crate::settings::{MAX_ROD_EVERY_MIN, TimeOfDay};
    let id = rod_rule_id(index);
    let choices = super::rod_icons::choices(NO_ROD, owned_rods, &rule.rod);
    let mut edit = None;
    let mut rod = rule.rod.clone();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("Rule {}", index + 1)).color(super::theme::text()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if totem_picker::mini_button(ui, Mini::Remove, true).clicked() {
                edit = Some(TotemEdit::Remove(index));
            }
            if totem_picker::mini_button(ui, Mini::Down, index + 1 < count).clicked() {
                edit = Some(TotemEdit::Down(index));
            }
            if totem_picker::mini_button(ui, Mini::Up, index > 0).clicked() {
                edit = Some(TotemEdit::Up(index));
            }
            super::choice_picker::field(ui, id, &rod, &choices, TOTEM_PICKER_WIDTH);
        });
    });
    // A rod newer than the list can be typed: the swap searches the bag for it.
    super::choice_picker::list_or_typed(ui, id, &mut rod, &choices);
    rule.rod = rod;
    let normal = crate::settings::RodRule::default();
    widgets::setting(ui, "Time", |ui| {
        widgets::reset_icon(ui, &mut rule.time, normal.time);
        ui.allocate_ui(egui::Vec2::new(TOTEM_PICKER_WIDTH, widgets::CONTROL_HEIGHT), |ui| {
            widgets::segmented(ui, &mut rule.time, &[(TimeOfDay::Any, "Any"), (TimeOfDay::Day, "Day"), (TimeOfDay::Night, "Night")]);
        });
    });
    let weather_id = id.with("weather");
    widgets::setting_hint(ui, "Weather", Some("The rule holds only while the weather is this one. Any weather: no weather rule."), |ui| {
        widgets::reset_icon(ui, &mut rule.weather, normal.weather.clone());
        super::choice_picker::field(ui, weather_id, &rule.weather, &WEATHERS, TOTEM_FIELD_WIDTH);
    });
    super::choice_picker::list(ui, weather_id, &mut rule.weather, &WEATHERS);
    widgets::setting_hint(ui, "Only during events", Some("The rule holds only while a server or admin event is on."), |ui| {
        widgets::reset_icon(ui, &mut rule.event_only, normal.event_only);
        widgets::switch(ui, &mut rule.event_only);
    });
    let every = "When several rules with an Every time hold, their rods take turns, each kept this many minutes. Off: no turns.";
    widgets::setting_hint(ui, "Every", Some(every), |ui| {
        widgets::reset_icon(ui, &mut rule.every_min, normal.every_min);
        let slider = egui::Slider::new(&mut rule.every_min, 0..=MAX_ROD_EVERY_MIN)
            .custom_formatter(|value, _| if value < 1.0 { "Off".into() } else { format!("{value:.0} min") })
            // Typed text: a number of minutes ("30" or "30 min"), or "off" for 0.
            .custom_parser(|text| {
                let text = text.trim().to_lowercase();
                if text.starts_with("off") {
                    return Some(0.0);
                }
                text.trim_end_matches("min").trim().parse::<f64>().ok()
            });
        widgets::slider(ui, slider);
    });
    edit
}

/// The Fishing header while Harpoon mode is on.
fn harpoon_summary(settings: &Settings) -> String {
    let skipped = match settings.harpoon_skip_rarities.len() {
        0 => String::new(),
        n => format!(" \u{b7} {n} skipped"),
    };
    format!("\u{b7} Harpoon \u{b7} Lead {} ms \u{b7} Cooldown {} ms{skipped}", settings.harpoon_lead_ms, settings.harpoon_rest_ms)
}

fn harpoon(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let lead = "How far ahead of a swimming fish the harpoon is aimed. More for faster fish.";
    widgets::setting_hint(ui, "Lead time", Some(lead), |ui| {
        widgets::reset_icon(ui, &mut settings.harpoon_lead_ms, normal.harpoon_lead_ms);
        number(ui, &mut settings.harpoon_lead_ms, millis(MAX_HARPOON_LEAD_MS));
    });
    let rest = "The harpoon gun's cooldown: how long it waits after a catch before the next shot. 5200 ms fits the Steady Harpoon Gun; a shot sooner does not fire.";
    widgets::setting_hint(ui, "Cooldown", Some(rest), |ui| {
        widgets::reset_icon(ui, &mut settings.harpoon_rest_ms, normal.harpoon_rest_ms);
        number(ui, &mut settings.harpoon_rest_ms, Field { range: MIN_HARPOON_REST_MS..=MAX_HARPOON_REST_MS, speed: 1.0, unit: " ms" });
    });
    let travel = "How long the cursor takes to glide onto a new PULL button in the minigame. Lower is faster, but very low can make the game miss the cursor coming in: it has to see the cursor move into the button before the ring turns blue and a click counts.";
    widgets::setting_hint(ui, "Travel time", Some(travel), |ui| {
        widgets::reset_icon(ui, &mut settings.harpoon_travel_ms, normal.harpoon_travel_ms);
        // A narrower track than egui's default keeps the row, and its info icon, inside the window.
        ui.spacing_mut().slider_width = 110.0;
        widgets::slider(ui, egui::Slider::new(&mut settings.harpoon_travel_ms, 0..=MAX_HARPOON_TRAVEL_MS).suffix(" ms"));
    });
    widgets::caption_hint(ui, "Shoot these rarities", "Untick a rarity and the harpoon leaves its fish alone.");
    egui::Grid::new("harpoon-rarities").num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| {
        for (index, rarity) in RARITIES.iter().enumerate() {
            let mut shoot = !settings.harpoon_skip_rarities.iter().any(|skipped| skipped.eq_ignore_ascii_case(rarity));
            if ui.checkbox(&mut shoot, *rarity).changed() {
                settings.harpoon_skip_rarities.retain(|skipped| !skipped.eq_ignore_ascii_case(rarity));
                if !shoot {
                    settings.harpoon_skip_rarities.push((*rarity).to_string());
                }
            }
            if index % 3 == 2 {
                ui.end_row();
            }
        }
    });
}

/// Never the webhook address itself, only whether one is set.
fn alerts_summary(settings: &Settings) -> String {
    let webhook = if settings.discord_webhook.0.trim().is_empty() { "No webhook" } else { "Webhook set" };
    let pings = [settings.ping_hunts, settings.ping_events, settings.ping_rare_catches, settings.ping_session_summary]
        .iter()
        .filter(|on| **on)
        .count();
    format!("\u{b7} {webhook} \u{b7} {pings} pings on")
}

fn app_summary(settings: &Settings) -> String {
    let top = if settings.always_on_top { "On top" } else { "Not on top" };
    let debug = if settings.debug_mode { " \u{b7} Debug on" } else { "" };
    format!("\u{b7} {} / {} \u{b7} {top}{debug}", settings.hotkey.label(), settings.export_hotkey.label())
}

/// One number field: its range, how fast a drag changes it, and the unit shown after it.
pub(super) struct Field<N> {
    pub range: RangeInclusive<N>,
    pub speed: f64,
    pub unit: &'static str,
}

pub(super) fn number<N: egui::emath::Numeric>(ui: &mut Ui, value: &mut N, field: Field<N>) {
    let drag = egui::DragValue::new(value).range(field.range).speed(field.speed).suffix(field.unit);
    ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
}

pub(super) fn millis(max: u64) -> Field<u64> {
    Field { range: 0..=max, speed: 1.0, unit: " ms" }
}

fn cast(ui: &mut Ui, config: &mut Config, normal: &Config) {
    let modes = [(CastMode::Short, "Short"), (CastMode::Perfect, "Perfect"), (CastMode::Custom, "Custom")];
    picker_row(ui, "Cast", &mut config.cast_mode, &modes);
    widgets::explain(ui, cast_direction(config.cast_mode));
    // Touching the power picks Custom, so the value you set is the one used.
    let mut touched = false;
    widgets::setting(ui, "Custom power", |ui| {
        widgets::reset_icon(ui, &mut config.cast_power_custom, normal.cast_power_custom);
        let drag = egui::DragValue::new(&mut config.cast_power_custom).range(MIN_CAST_POWER..=MAX_PERCENT).speed(0.5).suffix(" %");
        let response = ui.add_sized([FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        touched = response.changed() || response.clicked() || response.drag_started() || response.gained_focus();
    });
    if touched {
        config.cast_mode = CastMode::Custom;
    }
}

fn shake(ui: &mut Ui, config: &mut Config) {
    let modes = [(ShakeMode::Enter, "Enter"), (ShakeMode::Click, "Click")];
    picker_row(ui, "Shake", &mut config.shake_mode, &modes);
    widgets::explain(ui, shake_direction(config.shake_mode));
}

/// A label and its picker on one line, the picker taking the rest of the width.
fn picker_row<T: Copy + PartialEq>(ui: &mut Ui, label: &str, current: &mut T, options: &[(T, &str)]) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(PICKER_LABEL_WIDTH, ui.spacing().interact_size.y), egui::Sense::hover());
        ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, label, egui::TextStyle::Body.resolve(ui.style()), crate::ui::theme::text());
        widgets::segmented(ui, current, options);
    });
}

/// What each cast mode does, in a player's words.
pub(super) fn cast_direction(mode: CastMode) -> &'static str {
    match mode {
        CastMode::Short => "Lets go at 28% power: a quick, short cast. The fastest loop.",
        CastMode::Perfect => "Holds to 96% power for a full cast. Slower than Short.",
        CastMode::Custom => "Lets go at your Custom power. Click or drag the power to use it.",
    }
}

/// What each shake mode does, in a player's words.
pub(super) fn shake_direction(mode: ShakeMode) -> &'static str {
    match mode {
        ShakeMode::Enter => "Presses Enter on each shake. The fastest way to shake.",
        ShakeMode::Click => "Clicks each shake button on screen. Use it if Enter does nothing.",
    }
}

fn reel(ui: &mut Ui, config: &mut Config, normal: &Config) {
    let perfect = "Dodges harder so the fish never slips, to keep the Perfect Catch bonus. Catches take a little longer.";
    widgets::setting_hint(ui, "Perfect catch", Some(perfect), |ui| {
        widgets::reset_icon(ui, &mut config.reel.perfect_catch, normal.reel.perfect_catch);
        widgets::switch(ui, &mut config.reel.perfect_catch);
    });
}

fn extras_summary(settings: &Settings) -> String {
    let lower = |on: bool| on_off(on).to_lowercase();
    format!("\u{b7} Nuke {} \u{b7} Aquarium {}", lower(settings.auto_nuke_balance), lower(settings.auto_aquarium))
}

/// The helpers that run beside fishing: the nuke balance and the aquarium.
fn extras(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let nuke_hint = "Balances the Nuke minigame (\"Balance The Nuke!\") with Q and E whenever it is on screen, even with the macro stopped. Everything else waits until it ends. Off: the macro does nothing during it.";
    widgets::setting_hint(ui, "Auto balance nuke", Some(nuke_hint), |ui| {
        widgets::reset_icon(ui, &mut settings.auto_nuke_balance, normal.auto_nuke_balance);
        widgets::switch(ui, &mut settings.auto_nuke_balance);
    });
    aquarium(ui, settings);
}

fn aquarium(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    widgets::setting_hint(ui, "Auto aquarium", Some("Feeds the aquarium on its own while the macro runs, every 60 min."), |ui| {
        widgets::reset_icon(ui, &mut settings.auto_aquarium, normal.auto_aquarium);
        widgets::switch(ui, &mut settings.auto_aquarium);
    });
    let buy_hint = "Also presses Buy on each shop food that scrolls under the cursor, once per food each feed.";
    widgets::setting_hint(ui, "Buy food each feed (spends C$)", Some(buy_hint), |ui| {
        widgets::reset_icon(ui, &mut settings.aquarium_buy_food, normal.aquarium_buy_food);
        widgets::switch(ui, &mut settings.aquarium_buy_food);
    });
}

/// The Discord pings: where they go, who is mentioned, and what is worth one.
fn discord_section(ui: &mut Ui, settings: &mut Settings) -> Option<SettingsAction> {
    let normal = Settings::default();
    let shown_id = ui.scope_id().with("webhook-shown");
    let mut shown = ui.data(|data| data.get_temp::<bool>(shown_id)).unwrap_or(false);
    widgets::setting(ui, "Webhook", |ui| {
        if ui.small_button(if shown { "Hide" } else { "Show" }).clicked() {
            shown = !shown;
        }
        let field = egui::TextEdit::singleline(&mut settings.discord_webhook.0).password(!shown).desired_width(widgets::row_field_width(ui));
        ui.add(field.hint_text("off"));
    });
    ui.data_mut(|data| data.insert_temp(shown_id, shown));
    let webhook = settings.discord_webhook.0.trim();
    let usable = discord::is_webhook_url(webhook);
    if !webhook.is_empty() && !usable {
        widgets::warning(ui, "Not a Discord webhook address. It starts with https://discord.com/api/webhooks/");
    }
    widgets::setting(ui, "Mention user ID", |ui| {
        widgets::reset_icon(ui, &mut settings.discord_ping_user_id, normal.discord_ping_user_id.clone());
        let field = egui::TextEdit::singleline(&mut settings.discord_ping_user_id).char_limit(USER_ID_MAX_DIGITS).desired_width(widgets::row_field_width(ui));
        if ui.add(field.hint_text("nobody")).changed() {
            settings.discord_ping_user_id.retain(|c| c.is_ascii_digit());
        }
    });
    widgets::setting(ui, "Ping hunts", |ui| {
        widgets::reset_icon(ui, &mut settings.ping_hunts, normal.ping_hunts);
        widgets::switch(ui, &mut settings.ping_hunts);
    });
    widgets::setting(ui, "Ping server events", |ui| {
        widgets::reset_icon(ui, &mut settings.ping_events, normal.ping_events);
        widgets::switch(ui, &mut settings.ping_events);
    });
    widgets::setting(ui, "Ping rare catches", |ui| {
        widgets::reset_icon(ui, &mut settings.ping_rare_catches, normal.ping_rare_catches);
        widgets::switch(ui, &mut settings.ping_rare_catches);
    });
    ui.add_enabled_ui(settings.ping_rare_catches, |ui| {
        widgets::setting(ui, "Rare from", |ui| {
            widgets::reset_icon(ui, &mut settings.rare_chance, normal.rare_chance);
            let drag = egui::DragValue::new(&mut settings.rare_chance).range(MIN_RARE_CHANCE..=MAX_RARE_CHANCE).speed(100.0).prefix("1 in ");
            ui.add_sized([RARE_FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
    });
    widgets::setting(ui, "Summary when the macro stops", |ui| {
        widgets::reset_icon(ui, &mut settings.ping_session_summary, normal.ping_session_summary);
        widgets::switch(ui, &mut settings.ping_session_summary);
    });
    widgets::setting_hint(ui, "Ping when it stops by itself", Some("Also when nothing was caught for 5 minutes. Your own Stop never pings."), |ui| {
        widgets::reset_icon(ui, &mut settings.ping_stops, normal.ping_stops);
        widgets::switch(ui, &mut settings.ping_stops);
    });
    widgets::setting_hint(ui, "Count this fish", Some("Part of the name is enough. The Main tab shows how many were caught and how many an hour."), |ui| {
        widgets::reset_icon(ui, &mut settings.target_fish, normal.target_fish.clone());
        ui.add(egui::TextEdit::singleline(&mut settings.target_fish).char_limit(60).desired_width(widgets::row_field_width(ui)).hint_text("Radiant Crystal"));
    });
    ui.add_enabled_ui(!settings.target_fish.trim().is_empty(), |ui| {
        widgets::setting_hint(ui, "Ping every", Some("Pings each time this many of them are caught. 0 never pings."), |ui| {
            widgets::reset_icon(ui, &mut settings.target_goal, normal.target_goal);
            let drag = egui::DragValue::new(&mut settings.target_goal).range(0..=crate::settings::MAX_TARGET_GOAL);
            ui.add_sized([RARE_FIELD_WIDTH, ui.spacing().interact_size.y], drag);
        });
    });
    let mut action = None;
    widgets::setting(ui, "Test message", |ui| {
        let emphasis = if usable { widgets::Emphasis::Quiet } else { widgets::Emphasis::Disabled };
        let spec = widgets::ButtonSpec { label: "Send test", emphasis, size: egui::Vec2::new(TEST_BUTTON_WIDTH, widgets::CONTROL_HEIGHT) };
        if widgets::button(ui, &spec).clicked() && usable {
            action = Some(SettingsAction::TestDiscord);
        }
    });
    action
}

fn app(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    widgets::setting(ui, "Start and stop key", |ui| {
        widgets::reset_icon(ui, &mut settings.hotkey, normal.hotkey);
        key_picker(ui, ("start-key", &mut settings.hotkey));
    });
    widgets::setting(ui, "Export watched key", |ui| {
        widgets::reset_icon(ui, &mut settings.export_hotkey, normal.export_hotkey);
        key_picker(ui, ("export-key", &mut settings.export_hotkey));
    });
    widgets::setting(ui, "Always on top", |ui| {
        widgets::reset_icon(ui, &mut settings.always_on_top, normal.always_on_top);
        widgets::switch(ui, &mut settings.always_on_top);
    });
    let calm = "Slides, fades and the light/dark wipe finish at once.";
    widgets::setting_hint(ui, "Reduce motion", Some(calm), |ui| {
        widgets::reset_icon(ui, &mut settings.reduce_motion, normal.reduce_motion);
        widgets::switch(ui, &mut settings.reduce_motion);
    });
}

fn tools_summary(settings: &Settings) -> String {
    let on: Vec<&str> = [(settings.debug_mode, "Deep logs"), (settings.advanced_mode, "Advanced"), (settings.performance_boost, "Boost")]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
    if on.is_empty() { "\u{b7} All off".into() } else { format!("\u{b7} {}", on.join(" \u{b7} ")) }
}

/// Deep logs, Advanced mode and the performance switches.
fn tools(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let debug = "Records every reel tick (fish and bar), reel screen snapshots, every chore step and harpoon detail to macro.log and the dumps folder, for bug reports. The log grows fast.";
    widgets::setting_hint(ui, "Deep logs (debug)", Some(debug), |ui| {
        widgets::reset_icon(ui, &mut settings.debug_mode, normal.debug_mode);
        widgets::switch(ui, &mut settings.debug_mode);
    });
    let advanced = "Shows the Advanced tab, where every timing can be tweaked, and the rod's stats on the Main tab.";
    widgets::setting_hint(ui, "Advanced mode", Some(advanced), |ui| {
        widgets::reset_icon(ui, &mut settings.advanced_mode, normal.advanced_mode);
        widgets::switch(ui, &mut settings.advanced_mode);
    });
    performance(ui, settings);
}

/// Performance boost and Split Roblox threads, with what each is doing now.
fn performance(ui: &mut Ui, settings: &mut Settings) {
    let normal = Settings::default();
    let boost = "Roblox runs at high priority on the first CCD's CPUs (its own L3 cache) and Lurebound on the last CCD's. Off puts Roblox back as it was.";
    widgets::setting_hint(ui, "Performance boost", Some(boost), |ui| {
        widgets::reset_icon(ui, &mut settings.performance_boost, normal.performance_boost);
        widgets::switch(ui, &mut settings.performance_boost);
    });
    let split = "Gives Roblox's busiest thread (main/render) one core of its own and the other threads the rest of the first CCD. Needs the boost. Stops by itself if Roblox refuses.";
    widgets::setting_hint(ui, "Split Roblox threads", Some(split), |ui| {
        widgets::reset_icon(ui, &mut settings.split_roblox_threads, normal.split_roblox_threads);
        ui.add_enabled_ui(settings.performance_boost, |ui| widgets::switch(ui, &mut settings.split_roblox_threads));
    });
    let status = crate::perf::status();
    for line in [status.boost, status.split].into_iter().flatten() {
        ui.add(egui::Label::new(widgets::dim(line)).truncate());
    }
}

fn key_picker(ui: &mut Ui, (id, key): (&str, &mut FunctionKey)) {
    egui::ComboBox::from_id_salt(id).width(FIELD_WIDTH).selected_text(key.label()).show_ui(ui, |ui| {
        for choice in KEYS {
            ui.selectable_value(key, choice, choice.label());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Secret;

    fn draw(settings: &mut Settings) -> Option<SettingsAction> {
        let mut action = None;
        crate::ui::draw_headless(&egui::Context::default(), |ui| action = show(ui, settings));
        action
    }

    #[test]
    fn given_default_settings_when_the_settings_tab_is_laid_out_then_it_draws_and_changes_nothing() {
        let mut settings = Settings::default();
        assert_eq!(draw(&mut settings), None);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn given_default_settings_when_the_settings_tab_is_laid_out_then_hints_are_not_standalone_labels() {
        let mut settings = Settings::default();
        let text = crate::ui::headless_text(|ui| {
            show(ui, &mut settings);
        });
        for hint in ["Custom power is used only", "Feeds the aquarium", "Also presses Buy", "Timings and fine tuning"] {
            assert!(!text.contains(hint), "{hint}");
        }
    }

    #[test]
    fn the_fishing_section_shows_the_harpoon_settings_in_harpoon_mode() {
        let mut settings = Settings { mode: Mode::Harpoon, ..Settings::default() };
        settings.sections_open.fishing = false;
        let closed = crate::ui::headless_text(|ui| {
            show(ui, &mut settings);
        });
        assert!(closed.contains("Lead 250 ms") && closed.contains("Cooldown 5200 ms"), "{closed}");
        settings.sections_open.fishing = true;
        let open = crate::ui::headless_text(|ui| {
            show(ui, &mut settings);
        });
        assert!(open.contains("Rod fishing") && open.contains("Lead time") && open.contains("Divine Secret"), "{open}");
        assert!(open.contains("Travel time"), "{open}");
        assert!(!open.contains("Custom power"), "no rod settings in harpoon mode");
        assert_eq!(settings.harpoon_lead_ms, Settings::default().harpoon_lead_ms);
    }

    #[test]
    fn given_a_webhook_good_or_bad_when_the_settings_tab_is_laid_out_then_it_draws_and_sends_no_test() {
        for webhook in ["https://discord.com/api/webhooks/1/token", "not a webhook"] {
            let mut settings = Settings { discord_webhook: Secret(webhook.into()), ping_rare_catches: false, ..Settings::default() };
            assert_eq!(draw(&mut settings), None, "{webhook}");
            assert_eq!(settings.discord_webhook.0, webhook);
        }
    }

    #[test]
    fn the_totem_section_shows() {
        let mut settings = Settings { auto_totem: true, ..Settings::default() };
        settings.sections_open.totem = true;
        let owner = crate::ui::headless_text(|ui| {
            show(ui, &mut settings);
        });
        assert!(owner.contains("Totem") && owner.contains("Auto totem"), "{owner}");
    }

    #[test]
    fn rod_profiles_show_with_their_choices() {
        let mut settings = Settings::default();
        settings.sections_open.rod_profiles = true;
        let before = settings.clone();
        let text = crate::ui::headless_text(|ui| {
            super::super::rod_tab::show(ui, &mut settings, &[]);
        });
        for wanted in ["Rod profiles", "1 profile", "Profile 1", "Castbound", "Perfect catch", "Config", "Attacks", "Dodge all", "Only deadly", "Ignore", "Add a profile"] {
            assert!(text.contains(wanted), "lacks {wanted}: {text}");
        }
        let rods = ["Castbound".to_string(), "Noiseform".to_string()];
        let owner = crate::ui::headless_text(|ui| {
            super::super::rod_tab::show(ui, &mut settings, &rods);
        });
        assert!(owner.contains("Profile 1") && owner.contains("Castbound"), "{owner}");
        assert_eq!(settings, before, "drawing changes nothing");
        settings.rod_profiles.clear();
        assert_eq!(rod_profiles_summary(&settings), "\u{b7} None");
    }

    #[test]
    fn the_rod_swapper_shows_its_rules() {
        let mut settings = Settings { rod_swap: true, ..Settings::default() };
        settings.sections_open.rod_swap = true;
        settings.rod_rules.push(crate::settings::RodRule { rod: "Trident Rod".into(), every_min: 0, ..Default::default() });
        let rods = ["Noiseform".to_string(), "Trident Rod".to_string()];
        let owner = crate::ui::headless_text(|ui| {
            super::super::rod_tab::show(ui, &mut settings, &rods);
        });
        assert!(owner.contains("Rod swapper") && owner.contains("Rule 1") && owner.contains("Only during events"), "{owner}");
        assert!(owner.contains("Trident Rod") && owner.contains("Off"), "{owner}");
        let typed = crate::ui::headless_text(|ui| {
            super::super::rod_tab::show(ui, &mut settings, &[]);
        });
        assert!(typed.contains("Rule 1"), "with no rods read the name is typed: {typed}");
    }

    #[test]
    fn advanced_mode_is_a_switch_in_logs_and_performance() {
        let mut settings = Settings::default();
        settings.sections_open.tools = true;
        let text = crate::ui::headless_text(|ui| {
            show(ui, &mut settings);
        });
        assert!(text.contains("Advanced mode") && text.contains("Reset everything"), "{text}");
    }

}
