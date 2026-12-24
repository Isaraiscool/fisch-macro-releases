// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Main tab: status, rod, config switch, bar preview, one stats row and the buttons. The rest is on the Fish,
//! World and Log tabs.

use super::preview::{self, PreviewView};
use super::theme;
use super::widgets::{self, ButtonSpec, Emphasis, Lit};
use crate::bugcode;
use crate::error::StopReason;
use crate::game::Enchant;
use crate::offsets::{OffsetsStatus, offsets_line};
use crate::settings::{ConfigName, FunctionKey, HarpoonTarget, Mode, Settings};
use crate::stats::format_runtime;
use crate::worker::{self, AttachStatus, Snapshot};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText, Sense, Ui, UiBuilder, Vec2};

const NO_VALUE: &str = "-";
pub const SECTION_GAP: f32 = 4.0;
const ROW_HEIGHT: f32 = 18.0;
const MARK_SIZE: f32 = 14.0;

/// What the Main tab draws from.
pub struct MainView<'a> {
    pub snapshot: &'a Snapshot,
    pub settings: &'a Settings,
    pub preview: Option<PreviewView>,
    /// A problem on the GUI's side, such as a hotkey another program holds.
    pub notice: Option<&'a str>,
}

impl MainView<'_> {
    /// Appraise mode is on and counts: Start and the start key appraise instead of fishing.
    fn appraising_mode(&self) -> bool {
        self.settings.auto_appraise
    }

    /// Proactive mode: the tab shows only the status, the mode, the config and a see-through Pause.
    fn proactive_mode(&self) -> bool {
        self.settings.mode == Mode::Proactive && !self.appraising_mode()
    }
}

/// The hint beside the Appraise mode row.
const APPRAISE_MODE_HINT: &str = "When on, F1 starts and stops auto appraise at the Appraiser instead of fishing.";

/// A click on the Main tab, applied by the window after the frame is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainAction {
    Start,
    Stop,
    RetryOffsets,
    Switch(ConfigName),
    Mode(Mode),
    /// The harpoon's Target row picked the nearest or the rarest fish.
    Target(HarpoonTarget),
    /// The Appraise mode switch was flipped to this.
    AppraiseMode(bool),
    /// The harpoon's Shoot first list is now this.
    ShootFirst(Vec<String>),
}

pub fn show(ui: &mut Ui, view: &MainView) -> Option<MainAction> {
    let mut action = None;
    status(ui, view, &mut action);
    ui.add_space(SECTION_GAP);
    rod_rows(ui, view, &mut action);
    ui.add_space(SECTION_GAP);
    if view.proactive_mode() {
        buttons_at_bottom(ui, view, &mut action);
        return action;
    }
    // The bar preview only while a reel is on screen: no empty box while idle.
    if let Some(preview) = view.preview.as_ref() {
        preview::show(ui, Some(preview));
        ui.add_space(SECTION_GAP);
    }
    stats(ui, view.snapshot);
    hunts_row(ui, view.snapshot);
    buttons_at_bottom(ui, view, &mut action);
    action
}

/// The hunts and migrations running now, only while one runs.
fn hunts_row(ui: &mut Ui, snapshot: &Snapshot) {
    let Some(names) = snapshot.world_state.as_deref().and_then(|state| state.spawns.as_deref()).filter(|names| !names.is_empty()) else {
        return;
    };
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        ui.label(widgets::dim("Hunts"));
        ui.add(egui::Label::new(widgets::value(names.join(", "))).wrap());
    });
}

fn buttons_at_bottom(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    let rest = ui.available_rect_before_wrap();
    let buttons = Rect::from_min_max(Pos2::new(rest.left(), rest.bottom() - widgets::BUTTON_HEIGHT), rest.max);
    ui.scope_builder(UiBuilder::new().max_rect(buttons), |ui| buttons_row(ui, view, action));
}

fn is_running(snapshot: &Snapshot) -> bool {
    snapshot.is_running()
}

/// True when the status line reports something that went wrong.
fn is_problem(snapshot: &Snapshot) -> bool {
    match snapshot.attach {
        AttachStatus::OffsetsDontFit => true,
        AttachStatus::Attached if !is_running(snapshot) => {
            let by_user = StopReason::User.to_string();
            snapshot.status.stop_reason.as_deref().is_some_and(|reason| reason != by_user)
        }
        _ => false,
    }
}

/// Retry is offered while offsets are waited for, could not be fetched, or do not fit.
fn needs_retry(status: &OffsetsStatus) -> bool {
    matches!(
        status,
        OffsetsStatus::WaitingForBuild { .. } | OffsetsStatus::Offline { .. } | OffsetsStatus::DontFit { .. }
    )
}

/// True once the offsets for the running Roblox build are in use.
fn offsets_ok(status: &OffsetsStatus) -> bool {
    matches!(status, OffsetsStatus::Ok { .. })
}

fn status(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    let snapshot = view.snapshot;
    let running = is_running(snapshot);
    ui.horizontal(|ui| {
        let (mark, dot) = ui.allocate_exact_size(Vec2::new(MARK_SIZE, ROW_HEIGHT), Sense::focusable_noninteractive());
        // The offsets status is in the tooltip of the dot (shown on hover or keyboard focus), and below only when
        // it is not ok. A screen reader reads it as the dot's name.
        let offsets = offsets_line(&snapshot.offsets);
        widgets::accessible(ui, &dot, eframe::egui::Role::Label, &offsets, None);
        if dot.has_focus() {
            dot.show_tooltip_text(&offsets);
        }
        dot.on_hover_text(offsets);
        if is_problem(snapshot) {
            widgets::paint_warning(ui, mark.center());
        } else {
            widgets::paint_dot(ui, mark.center(), if running { Lit::On } else { Lit::Off });
        }
        let color = if running || is_problem(snapshot) { theme::white() } else { theme::text() };
        let line = bugcode::tagged(&worker::status_line(snapshot), bugcode::of_status(snapshot));
        widgets::sliding_title(ui, &line, color, ROW_HEIGHT + 4.0);
    });
    if !offsets_ok(&snapshot.offsets) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if needs_retry(&snapshot.offsets) && ui.small_button("Retry").clicked() {
                    *action = Some(MainAction::RetryOffsets);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let line = bugcode::tagged(&offsets_line(&snapshot.offsets), bugcode::of_offsets(&snapshot.offsets));
                    ui.add(egui::Label::new(widgets::dim(line)).truncate());
                });
            });
        });
    }
    // In Appraise mode, how the last run ended while none is going (a running one is the status line).
    if view.appraising_mode() && !running && let Some(last) = snapshot.appraise_status.as_deref().filter(|last| snapshot.note.as_deref() != Some(*last)) {
        ui.add(egui::Label::new(widgets::dim(last)).truncate());
    }
    for note in [snapshot.note.as_deref(), view.notice].into_iter().flatten() {
        widgets::warning(ui, &bugcode::tagged(note, bugcode::of_note(note)));
    }
}

/// Owner build only: the switch that makes Start and the start key appraise.
fn appraise_mode_row(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    widgets::setting_hint(ui, "Appraise mode", Some(APPRAISE_MODE_HINT), |ui| {
        let mut on = view.settings.auto_appraise;
        if widgets::switch(ui, &mut on).changed() {
            *action = Some(MainAction::AppraiseMode(on));
        }
    });
}

fn rod_rows(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    if view.proactive_mode() {
        mode_row(ui, view, action);
        config_row(ui, view, action);
        return;
    }
    appraise_mode_row(ui, view, action);
    // Appraise mode overrides fishing: the rod, mode and config rows mean nothing to it.
    if view.appraising_mode() {
        return;
    }
    let snapshot = view.snapshot;
    let harpoon = view.settings.mode == Mode::Harpoon;
    // The rod and its stats mean nothing to the harpoon, so Harpoon mode leaves them out.
    if !harpoon {
        rod_line(ui, snapshot);
        // The rod's stats are for tinkering, so only Advanced mode shows them.
        if view.settings.advanced_mode {
            rod_stats_grid(ui, &snapshot.rod_stats);
        }
    }
    mode_row(ui, view, action);
    if harpoon {
        target_row(ui, view, action);
        super::shoot_first::show(ui, &view.settings.harpoon_priority_fish, action);
        return;
    }
    config_row(ui, view, action);
}

fn mode_row(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    widgets::labelled(ui, "Mode", |ui| {
        let mut mode = view.settings.mode;
        if widgets::segmented(ui, &mut mode, &[(Mode::Rod, "Rod fishing"), (Mode::Harpoon, "Harpoon"), (Mode::Proactive, "Proactive")]) {
            *action = Some(MainAction::Mode(mode));
        }
    });
}

fn config_row(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    widgets::labelled(ui, "Config", |ui| {
        let mut active = view.settings.active;
        let options = [(ConfigName::Dynamic, "Dynamic"), (ConfigName::Precise, "Precise")];
        if widgets::segmented(ui, &mut active, &options) {
            *action = Some(MainAction::Switch(active));
        }
    });
}

/// The hint beside the harpoon's Target row.
const TARGET_HINT: &str = "Nearest shoots the fish closest to you, the likeliest to be in range. Rarest shoots the rarest fish in view first: Divine Secret, then the special rarities (Relic, Limited, Apex and the like), then Secret, Exotic, Mythical and down; of equally rare fish, the nearest. A rarest fish that is out of range is left for a few seconds and the next rarest is tried.";

/// Harpoon mode only: which fish the harpoon goes for when several are in view.
fn target_row(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    widgets::labelled(ui, "Target", |ui| {
        // The icon first, from the right, so the choice fills only the room left and the icon stays in the window.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            super::icons::info_icon(ui, TARGET_HINT);
            let mut target = view.settings.harpoon_target;
            if widgets::segmented(ui, &mut target, &[(HarpoonTarget::Nearest, "Nearest"), (HarpoonTarget::Rarest, "Rarest")]) {
                *action = Some(MainAction::Target(target));
            }
        });
    });
}

fn rod_line(ui: &mut Ui, snapshot: &Snapshot) {
    widgets::labelled(ui, "Rod", |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let name = snapshot.rod.as_deref().unwrap_or("No rod read yet");
        ui.label(widgets::value(name));
        if snapshot.rod_profile {
            // A rod profile from the Rod tab changes the reel for this rod.
            ui.label(RichText::new("\u{b7} profile").color(theme::dim())).on_hover_text("A rod profile applies to this rod");
        }
        for enchant in &snapshot.enchants {
            ui.label(RichText::new(enchant_text(enchant)).color(enchant_color(enchant)));
        }
    });
}

/// "Propensity Spirit · Sanctified": the enchant's name and, when it has one, its affix.
pub fn enchant_text(enchant: &Enchant) -> String {
    match &enchant.affix {
        Some(affix) => format!("{} \u{b7} {affix}", enchant.name),
        None => enchant.name.clone(),
    }
}

/// The rod's live stats as a compact two-column grid of small text. "Caught" is left out: the Stats row has it.
fn rod_stats_grid(ui: &mut Ui, rod_stats: &[(String, String)]) {
    let shown: Vec<&(String, String)> = rod_stats.iter().filter(|(name, _)| name != "Caught").collect();
    if shown.is_empty() {
        return;
    }
    let small = egui::TextStyle::Small;
    egui::Grid::new("rod_stats").num_columns(4).spacing(Vec2::new(8.0, 1.0)).show(ui, |ui| {
        for pair in shown.chunks(2) {
            for (name, value) in pair {
                ui.label(RichText::new(name.as_str()).text_style(small.clone()).color(theme::dim()));
                ui.label(RichText::new(value.as_str()).text_style(small.clone()));
            }
            ui.end_row();
        }
    });
}

/// The colour the game draws the enchant in. White when it could not be read.
pub fn enchant_color(enchant: &Enchant) -> Color32 {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    enchant.color.map_or(theme::white(), |[r, g, b]| Color32::from_rgb(channel(r), channel(g), channel(b)))
}

fn stats(ui: &mut Ui, snapshot: &Snapshot) {
    let stats = &snapshot.stats;
    let cells = [
        ("Runtime", format_runtime(snapshot.runtime)),
        ("Caught", stats.caught().to_string()),
        ("Failed", stats.lost().to_string()),
        ("Per hour", per_hour_text(stats.fish_per_hour(snapshot.runtime))),
        ("Success", stats.success_rate().map_or(NO_VALUE.into(), |rate| format!("{:.0}%", rate * 100.0))),
    ];
    ui.columns(cells.len(), |columns| {
        for (column, (label, text)) in columns.iter_mut().zip(&cells) {
            widgets::stat(column, label, text);
        }
    });
    if let Some(line) = target_line(snapshot) {
        ui.add(egui::Label::new(widgets::dim(line)).truncate());
    }
}

/// "Radiant Crystal: 67 caught, 23 an hour". None without a target fish.
fn target_line(snapshot: &Snapshot) -> Option<String> {
    let target = snapshot.target_fish.trim();
    if target.is_empty() {
        return None;
    }
    let count = snapshot.stats.caught_of(target);
    let hours = snapshot.runtime.as_secs_f64() / 3600.0;
    let rate = if count > 0 && hours > 0.0 { format!(", {:.0} an hour", f64::from(count) / hours) } else { String::new() };
    Some(format!("{target}: {count} caught{rate}"))
}

pub fn per_hour_text(rate: Option<f64>) -> String {
    rate.map_or(NO_VALUE.into(), |rate| format!("{rate:.0}"))
}

/// "Start  F1" or "Stop  F1".
pub fn hotkey_label(verb: &str, key: FunctionKey) -> String {
    format!("{verb}  {}", key.label())
}

/// The main button: Stop while the macro runs, Start when Fisch is attached, otherwise off.
fn main_button(snapshot: &Snapshot) -> (&'static str, Emphasis) {
    match (is_running(snapshot), snapshot.attach) {
        (true, _) => ("Stop", Emphasis::Outline),
        (false, AttachStatus::Attached) => ("Start", Emphasis::Primary),
        (false, _) => ("Start", Emphasis::Disabled),
    }
}

/// Proactive mode watches on its own: its button is a see-through Pause while it watches, and Resume while paused.
fn proactive_button(verb: &'static str, emphasis: Emphasis) -> (&'static str, Emphasis) {
    match (verb, emphasis) {
        ("Stop", _) => ("Pause", Emphasis::Faded),
        (_, Emphasis::Disabled) => ("Resume", Emphasis::Disabled),
        _ => ("Resume", Emphasis::Primary),
    }
}

/// The main button's verb: "Start appraising" in Appraise mode while nothing runs.
fn button_verb(view: &MainView, verb: &'static str) -> &'static str {
    if verb == "Start" && view.appraising_mode() { "Start appraising" } else { verb }
}

fn buttons_row(ui: &mut Ui, view: &MainView, action: &mut Option<MainAction>) {
    let snapshot = view.snapshot;
    let (verb, emphasis) = main_button(snapshot);
    let (verb, emphasis) = if view.proactive_mode() { proactive_button(verb, emphasis) } else { (button_verb(view, verb), emphasis) };
    let size = Vec2::new(ui.available_width(), widgets::BUTTON_HEIGHT);
    let label = hotkey_label(verb, view.settings.hotkey);
    if widgets::button(ui, &ButtonSpec { label: &label, emphasis, size }).clicked() {
        *action = Some(if is_running(snapshot) { MainAction::Stop } else { MainAction::Start });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fishing::Phase;
    use std::time::Duration;
    use crate::catchlog::{CatchRecord, FishInfo, Shake};
    use crate::offsets::Origin;
    use crate::world::WorldState;

    fn record(fish: FishInfo, success: bool) -> CatchRecord {
        CatchRecord {
            timestamp: "2026-12-17 14:03:09.120".into(),
            fish,
            duration: Duration::from_millis(8_140),
            success,
            config: "Dynamic".into(),
            rod: Some("Noiseform".into()),
            shake: Some(Shake { mode: "Enter".into(), duration: Duration::from_millis(1_500) }),
        }
    }

    /// Every text the Main tab draws for `snapshot`, joined.
    fn drawn(snapshot: &Snapshot) -> String {
        let settings = Settings { advanced_mode: true, ..Settings::default() };
        let view = MainView { snapshot, settings: &settings, preview: None, notice: None };
        crate::ui::headless_text(|ui| {
            show(ui, &view);
        })
    }

    fn busy_snapshot(offsets: OffsetsStatus) -> Snapshot {
        let shiny = FishInfo {
            name: Some("Trout".into()),
            weight: Some("2.3kg".into()),
            chance: Some("1/60,000".into()),
            mutation: Some("Shiny".into()),
        };
        let mut stats = crate::stats::SessionStats::default();
        stats.record(&record(shiny.clone(), true));
        Snapshot {
            attach: AttachStatus::Attached,
            offsets,
            rod: Some("Noiseform".into()),
            enchants: vec![
                Enchant { name: "Ghastly".into(), color: None, affix: None },
                Enchant { name: "Cryogenic".into(), color: None, affix: None },
            ],
            rod_stats: vec![("Luck".into(), "290%".into()), ("Control".into(), "0".into()), ("Caught".into(), "6,846".into())],
            stats,
            world: Some("Rain".into()),
            world_state: Some(std::sync::Arc::new(WorldState { weather: "Rain".into(), ..WorldState::default() })),
            ..Snapshot::default()
        }
    }

    fn ok_offsets() -> OffsetsStatus {
        OffsetsStatus::Ok { build: "version-1".into(), origin: Origin::Bundled }
    }

    fn drawn_with(snapshot: &Snapshot, settings: &Settings) -> String {
        let view = MainView { snapshot, settings, preview: None, notice: None };
        crate::ui::headless_text(|ui| {
            show(ui, &view);
        })
    }

    #[test]
    fn proactive_mode_turns_the_main_button_into_a_see_through_pause() {
        assert!(proactive_button("Stop", Emphasis::Outline) == ("Pause", Emphasis::Faded));
        assert!(proactive_button("Start", Emphasis::Primary) == ("Resume", Emphasis::Primary));
        assert!(proactive_button("Start", Emphasis::Disabled) == ("Resume", Emphasis::Disabled));
    }

    #[test]
    fn in_appraise_mode_start_says_it_appraises() {
        let snapshot = busy_snapshot(ok_offsets());
        let off = Settings::default();
        let text = drawn_with(&snapshot, &off);
        assert!(text.contains("Appraise mode") && text.contains("Start  F1") && !text.contains("Start appraising"), "{text}");
        let on = Settings { auto_appraise: true, ..Settings::default() };
        let snapshot = Snapshot { appraise_status: Some("Appraising stopped by you: 3 tries, 417 C$".into()), note: Some("Join Fisch before appraising".into()), ..snapshot };
        let text = drawn_with(&snapshot, &on);
        assert!(text.contains("Start appraising  F1"), "{text}");
        assert!(text.contains("417 C$") && text.contains("Join Fisch before appraising"), "the last run and the refusal show on Main: {text}");
        assert!(!text.contains("Config"), "fishing rows step aside in Appraise mode: {text}");
    }

    #[test]
    fn the_start_button_names_its_hotkey() {
        assert_eq!(hotkey_label("Start", FunctionKey::F1), "Start  F1");
        assert_eq!(hotkey_label("Stop", FunctionKey::F12), "Stop  F12");
    }

    #[test]
    fn start_is_on_only_when_fisch_is_attached() {
        let mut snapshot = Snapshot { attach: AttachStatus::Attached, ..Snapshot::default() };
        assert!(main_button(&snapshot) == ("Start", Emphasis::Primary));
        snapshot.status.phase = Phase::Casting;
        assert!(main_button(&snapshot) == ("Stop", Emphasis::Outline));
        snapshot = Snapshot::default();
        assert!(main_button(&snapshot) == ("Start", Emphasis::Disabled));
    }

    #[test]
    fn the_main_tab_draws_with_nothing_known() {
        let snapshot = Snapshot::default();
        let settings = Settings::default();
        let view = MainView { snapshot: &snapshot, settings: &settings, preview: None, notice: None };
        crate::ui::draw_headless(&egui::Context::default(), |ui| assert_eq!(show(ui, &view), None));
    }

    #[test]
    fn the_main_tab_shows_the_status_rod_config_one_stats_row_and_the_buttons() {
        let text = drawn(&busy_snapshot(ok_offsets()));
        for wanted in ["Noiseform", "Config", "Runtime", "Caught", "Per hour", "Success", "Start"] {
            assert!(text.contains(wanted), "Main lacks {wanted}: {text}");
        }
    }

    #[test]
    fn the_mode_row_is_above_the_config_row_and_harpoon_mode_hides_the_config_row() {
        let snapshot = busy_snapshot(ok_offsets());
        let text = drawn(&snapshot);
        assert!(text.contains("Mode") && text.contains("Rod fishing") && text.contains("Harpoon"), "{text}");
        assert!(text.contains("Config") && text.find("Mode") < text.find("Config"), "{text}");
        let settings = Settings { mode: Mode::Harpoon, ..Settings::default() };
        let view = MainView { snapshot: &snapshot, settings: &settings, preview: None, notice: None };
        let harpoon_text = crate::ui::headless_text(|ui| {
            show(ui, &view);
        });
        assert!(harpoon_text.contains("Mode") && !harpoon_text.contains("Config"), "{harpoon_text}");
        assert!(!harpoon_text.contains("Noiseform") && !harpoon_text.contains("Lure Speed"), "no rod or rod stats in harpoon mode: {harpoon_text}");
    }

    #[test]
    fn the_target_row_shows_only_in_harpoon_mode() {
        let snapshot = busy_snapshot(ok_offsets());
        let rod_text = drawn(&snapshot);
        assert!(!rod_text.contains("Target") && !rod_text.contains("Rarest"), "{rod_text}");
        let settings = Settings { mode: Mode::Harpoon, ..Settings::default() };
        let view = MainView { snapshot: &snapshot, settings: &settings, preview: None, notice: None };
        let harpoon_text = crate::ui::headless_text(|ui| {
            show(ui, &view);
        });
        assert!(harpoon_text.contains("Target") && harpoon_text.contains("Nearest") && harpoon_text.contains("Rarest"), "{harpoon_text}");
        assert!(harpoon_text.find("Mode") < harpoon_text.find("Target"), "{harpoon_text}");
    }

    #[test]
    fn a_running_harpoon_hunt_shows_stop_and_a_running_dot() {
        let mut snapshot = Snapshot { attach: AttachStatus::Attached, ..Snapshot::default() };
        snapshot.harpoon = Some(crate::harpoon::Hunter::new(crate::harpoon::HarpoonSettings::default()).status());
        assert!(main_button(&snapshot) == ("Start", Emphasis::Primary));
        let mut running = crate::harpoon::Hunter::new(crate::harpoon::HarpoonSettings::default());
        running.start();
        snapshot.harpoon = Some(running.status());
        assert!(main_button(&snapshot) == ("Stop", Emphasis::Outline));
        assert!(is_running(&snapshot));
    }

    #[test]
    fn the_rod_stats_are_drawn_under_the_rod_line() {
        let text = drawn(&busy_snapshot(ok_offsets()));
        for wanted in ["Luck", "290%", "Control", "Ghastly", "Cryogenic"] {
            assert!(text.contains(wanted), "Main lacks {wanted}: {text}");
        }
        assert!(!text.contains("6,846"), "Caught stat should stay off the grid: {text}");
    }

    #[test]
    fn a_rod_profile_in_use_is_tagged_next_to_the_rod_name() {
        let plain = busy_snapshot(ok_offsets());
        assert!(!drawn(&plain).contains("profile"));
        let profiled = Snapshot { rod_profile: true, ..plain };
        assert!(drawn(&profiled).contains("\u{b7} profile"));
    }

    #[test]
    fn the_main_tab_leaves_out_what_moved_to_the_other_tabs() {
        let text = drawn(&busy_snapshot(ok_offsets()));
        let moved = [
            "Offsets ok", "Rain", "Enter shake", "Click shake", "No shake", "Mutations", "Recent catches", "Shiny",
            "Trout", "Weight", "Chance", "Fishing", "Explorer",
        ];
        for item in moved {
            assert!(!text.contains(item), "Main still shows {item}: {text}");
        }
    }

    #[test]
    fn the_offsets_line_shows_only_when_the_offsets_are_not_ok() {
        let offline = OffsetsStatus::Offline { build: "version-1".into() };
        assert!(drawn(&busy_snapshot(offline)).contains("Offline"));
        assert!(drawn(&busy_snapshot(OffsetsStatus::Unknown)).contains("Offsets not checked"));
        assert!(!drawn(&busy_snapshot(ok_offsets())).contains("Offsets"));
        assert!(offsets_ok(&ok_offsets()) && !offsets_ok(&OffsetsStatus::Unknown));
    }

    #[test]
    fn stats_texts_cover_the_empty_session() {
        assert_eq!(per_hour_text(None), "-");
    }

    #[test]
    fn an_unread_enchant_colour_is_white() {
        let unread = Enchant { name: "Rage".into(), color: None, affix: None };
        let pink = Enchant { name: "Propensity Spirit".into(), color: Some([1.0, 0.5, 0.0]), affix: Some("Sanctified".into()) };
        assert_eq!(enchant_color(&unread), theme::white());
        assert_eq!(enchant_color(&pink), Color32::from_rgb(255, 128, 0));
        assert_eq!(enchant_text(&pink), "Propensity Spirit \u{b7} Sanctified");
        assert_eq!(enchant_text(&unread), "Rage");
    }

    #[test]
    fn retry_is_offered_only_when_offsets_are_stuck() {
        let build = || "version-1".to_string();
        assert!(needs_retry(&OffsetsStatus::Offline { build: build() }));
        assert!(needs_retry(&OffsetsStatus::WaitingForBuild { build: build() }));
        assert!(!needs_retry(&OffsetsStatus::Fetching { build: build() }));
        assert!(!needs_retry(&OffsetsStatus::Unknown));
    }
}
