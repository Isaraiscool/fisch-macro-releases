// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! The user's settings, their limits, and a save that cannot leave a half-written file.

use crate::reel::{AttackMode, ReelProfile, ReelSettings, ReelStyle};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

pub const PERFECT_CAST_PERCENT: f32 = 96.0;
pub const SHORT_CAST_PERCENT: f32 = 28.0;
pub const MIN_CAST_POWER: f32 = 1.0;
pub const MAX_PERCENT: f32 = 100.0;
pub const MIN_CAST_TIMEOUT_MS: u64 = 5_000;
pub const MAX_CAST_TIMEOUT_MS: u64 = 120_000;
pub const MAX_EDGE_MARGIN: f32 = 0.5;
pub const MAX_LATENCY_MS: u32 = 500;
pub const MAX_DELAY_MS: u64 = 10_000;
pub const MAX_ACTION_DELAY_MS: u64 = 1_000;
pub const MIN_SHAKE_INTERVAL_MS: u64 = 1;
pub const MAX_SHAKE_INTERVAL_MS: u64 = 1_000;
/// A reel is never called complete below half.
pub const MIN_COMPLETION_THRESHOLD: f32 = 50.0;
/// The "1 in N" from which a catch counts as rare, and the limits of N.
pub const DEFAULT_RARE_CHANCE: u64 = 50_000;
/// How far ahead of a swimming fish the harpoon aims, and the limits, in milliseconds.
pub const DEFAULT_HARPOON_LEAD_MS: u64 = 250;
pub const MAX_HARPOON_LEAD_MS: u64 = 1_000;
/// How many rolls an auto enchant run may use by default, and the limits.
pub const DEFAULT_ENCHANT_ROLLS: u32 = 10;
pub const MIN_ENCHANT_ROLLS: u32 = 1;
pub const MAX_ENCHANT_ROLLS: u32 = 500;
/// Auto recharge keeps the rod's Power at or above this level, in percent.
pub const DEFAULT_RECHARGE_BELOW: u8 = 50;
pub const MIN_RECHARGE_BELOW: u8 = 5;
pub const MAX_RECHARGE_BELOW: u8 = 100;
/// The rest between one harpoon hunt and the next, and the limits, in milliseconds.
pub const DEFAULT_HARPOON_REST_MS: u64 = 5_200;
pub const MIN_HARPOON_REST_MS: u64 = 200;
pub const MAX_HARPOON_REST_MS: u64 = 15_000;
/// How long the cursor glides onto a new PULL button in the harpoon minigame, and the most it may take, in
/// milliseconds.
pub const DEFAULT_HARPOON_TRAVEL_MS: u64 = 10;
pub const MAX_HARPOON_TRAVEL_MS: u64 = 200;
/// How often a totem with no visible effect is used: the limits and the default, in minutes.
pub const MIN_TOTEM_EVERY_MIN: u64 = 2;
pub const MAX_TOTEM_EVERY_MIN: u64 = 120;
pub const DEFAULT_TOTEM_EVERY_MIN: u64 = 15;
pub const MIN_RARE_CHANCE: u64 = 2;
/// The most C$ one auto appraise run may spend by default, and the limits.
pub const DEFAULT_APPRAISE_CAP: u64 = 10_000;
pub const MIN_APPRAISE_CAP: u64 = 1;
pub const MAX_APPRAISE_CAP: u64 = 1_000_000_000;
/// The most appraisals one auto appraise run may pay for by default, and the limits.
pub const DEFAULT_APPRAISE_TRIES: u32 = 10;
pub const MIN_APPRAISE_TRIES: u32 = 0;
pub const MAX_APPRAISE_TRIES: u32 = 500;
/// The heaviest weight rule allowed, in kg.
pub const MAX_APPRAISE_WEIGHT_KG: f32 = 10_000_000.0;
pub const MAX_TARGET_GOAL: u32 = 100_000;
pub const MAX_RARE_CHANCE: u64 = 1_000_000_000_000;

const APP_FOLDER: &str = "fisch-macro";
const FILE_NAME: &str = "settings.json";
const TEMP_FILE_NAME: &str = "settings.json.tmp";
const BAD_FILE_NAME: &str = "settings.json.bad";
/// The virtual key of F1. The other function keys follow in order.
const VK_F1: u32 = 0x70;
/// Some editors put this mark at the start of a file. It is not part of the JSON.
const BYTE_ORDER_MARK: char = '\u{feff}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CastMode {
    Perfect,
    Short,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShakeMode {
    Enter,
    Click,
}

/// What the macro does: fish with the rod, hunt fish with the harpoon gun, or (Proactive) watch for casts made
/// by hand and play out their shake and reel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Rod,
    #[serde(alias = "spear")]
    Harpoon,
    /// While watching (F1 or Start), every cast the player makes by hand is taken over at its shake or reel and
    /// handed back after the reel. Uses the rod settings; never casts and runs no chores.
    Proactive,
}

/// Which fish the harpoon goes for when several are in view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarpoonTarget {
    /// The fish nearest the player, the likeliest to be in range.
    #[default]
    Nearest,
    /// The rarest fish in view; of equally rare ones, the nearest.
    Rarest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigName {
    #[serde(alias = "normal")]
    Dynamic,
    #[serde(alias = "tryhard")]
    Precise,
}

impl ConfigName {
    /// This config as it comes out of the box.
    pub fn normal(self) -> Config {
        match self {
            ConfigName::Dynamic => Config::dynamic(),
            ConfigName::Precise => Config::precise(),
        }
    }

    /// The name shown in the window and written in logs and the catch log.
    pub fn label(self) -> &'static str {
        match self {
            ConfigName::Dynamic => "Dynamic",
            ConfigName::Precise => "Precise",
        }
    }

    /// The reel style this config always uses.
    pub fn reel_style(self) -> ReelStyle {
        match self {
            ConfigName::Dynamic => ReelStyle::Dynamic,
            ConfigName::Precise => ReelStyle::Precise,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FunctionKey {
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
}

impl FunctionKey {
    /// The key's number: 1 for F1, 12 for F12.
    fn number(self) -> u32 {
        self as u32 + 1
    }

    /// The Windows virtual-key code.
    pub fn vk(self) -> u32 {
        VK_F1 + self.number() - 1
    }

    pub fn label(self) -> String {
        format!("F{}", self.number())
    }
}

/// One set of fishing values. The user keeps two: Dynamic and Precise. The config decides the reel style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cast_mode: CastMode,
    pub cast_power_custom: f32,
    pub cast_on_timeout: bool,
    pub cast_timeout_ms: u64,
    pub pre_cast_delay_ms: u64,
    pub post_cast_delay_ms: u64,
    pub completion_threshold: f32,
    pub fishing_action_delay_ms: u64,
    pub shake_mode: ShakeMode,
    pub shake_interval_ms: u64,
    #[serde(deserialize_with = "reel_from_file")]
    pub reel: ReelSettings,
}

impl Default for Config {
    fn default() -> Self {
        Config::dynamic()
    }
}

impl Config {
    pub fn dynamic() -> Config {
        Config {
            cast_mode: CastMode::Short,
            cast_power_custom: 96.0,
            cast_on_timeout: true,
            cast_timeout_ms: 15_000,
            pre_cast_delay_ms: 0,
            post_cast_delay_ms: 150,
            completion_threshold: 99.7,
            fishing_action_delay_ms: 1,
            shake_mode: ShakeMode::Enter,
            shake_interval_ms: 25,
            reel: ReelSettings {
                style: ReelStyle::Dynamic,
                perfect_catch: false,
                aggressiveness: 0.5,
                latency_ms: 40,
                edge_margin: 0.10,
            },
        }
    }

    /// The Precise preset. Its reel values come from a simulator sweep (2026-12-19, `precise_sweep` in
    /// src/reel/sim.rs): with 30 ms input latency instead of 40 ms the fish stayed in Castbound's shrinking bar
    /// through short freezes more often, and normal fish stayed in the bar better too.
    pub fn precise() -> Config {
        Config {
            cast_mode: CastMode::Custom,
            cast_power_custom: 5.0,
            fishing_action_delay_ms: 0,
            reel: ReelSettings {
                style: ReelStyle::Precise,
                perfect_catch: false,
                aggressiveness: 0.65,
                latency_ms: 30,
                edge_margin: 0.14,
            },
            ..Config::dynamic()
        }
    }

    /// The cast power, in percent, at which the button is let go.
    pub fn cast_threshold(&self) -> f32 {
        match self.cast_mode {
            CastMode::Perfect => PERFECT_CAST_PERCENT,
            CastMode::Short => SHORT_CAST_PERCENT,
            CastMode::Custom => limited(self.cast_power_custom, MIN_CAST_POWER..=MAX_PERCENT, MAX_PERCENT),
        }
    }

    /// The same config with every value inside its limits.
    pub fn normalized(self) -> Config {
        let defaults = Config::dynamic();
        Config {
            cast_power_custom: limited(self.cast_power_custom, MIN_CAST_POWER..=MAX_PERCENT, defaults.cast_power_custom),
            completion_threshold: limited(
                self.completion_threshold,
                MIN_COMPLETION_THRESHOLD..=MAX_PERCENT,
                defaults.completion_threshold,
            ),
            cast_timeout_ms: self.cast_timeout_ms.clamp(MIN_CAST_TIMEOUT_MS, MAX_CAST_TIMEOUT_MS),
            pre_cast_delay_ms: self.pre_cast_delay_ms.min(MAX_DELAY_MS),
            post_cast_delay_ms: self.post_cast_delay_ms.min(MAX_DELAY_MS),
            shake_interval_ms: self.shake_interval_ms.clamp(MIN_SHAKE_INTERVAL_MS, MAX_SHAKE_INTERVAL_MS),
            fishing_action_delay_ms: self.fishing_action_delay_ms.min(MAX_ACTION_DELAY_MS),
            reel: ReelSettings {
                aggressiveness: limited(self.reel.aggressiveness, 0.0..=1.0, defaults.reel.aggressiveness),
                edge_margin: limited(self.reel.edge_margin, 0.0..=MAX_EDGE_MARGIN, defaults.reel.edge_margin),
                latency_ms: self.reel.latency_ms.min(MAX_LATENCY_MS),
                ..self.reel
            },
            ..self
        }
    }
}

/// `value` held inside `range`. A value that is not a number becomes `fallback`.
fn limited(value: f32, range: RangeInclusive<f32>, fallback: f32) -> f32 {
    if value.is_nan() { fallback } else { value.clamp(*range.start(), *range.end()) }
}

/// The `reel` object as it may stand in the file: every key optional, numbers of any size.
#[derive(Deserialize)]
#[serde(default)]
struct ReelInFile {
    style: ReelStyle,
    perfect_catch: bool,
    aggressiveness: f32,
    latency_ms: u64,
    edge_margin: f32,
}

impl Default for ReelInFile {
    fn default() -> Self {
        let reel = Config::dynamic().reel;
        ReelInFile {
            style: reel.style,
            perfect_catch: reel.perfect_catch,
            aggressiveness: reel.aggressiveness,
            latency_ms: u64::from(reel.latency_ms),
            edge_margin: reel.edge_margin,
        }
    }
}

fn reel_from_file<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ReelSettings, D::Error> {
    let file = ReelInFile::deserialize(deserializer)?;
    Ok(ReelSettings {
        style: file.style,
        perfect_catch: file.perfect_catch,
        aggressiveness: file.aggressiveness,
        latency_ms: file.latency_ms.min(u64::from(MAX_LATENCY_MS)) as u32,
        edge_margin: file.edge_margin,
    })
}

/// A text that must not show up in a log, such as the Discord webhook address. It is saved as plain text
/// and never printed: `{:?}` shows only whether it is set.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "Secret(empty)" } else { "Secret(set)" })
    }
}

/// When in the day a totem may be used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeOfDay {
    #[default]
    Any,
    Day,
    Night,
}

/// One totem of the list and the conditions it is used under.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TotemRule {
    /// The totem's name as the hotbar shows it, such as "Sundial Totem".
    pub name: String,
    pub time: TimeOfDay,
    /// It is not used while the weather is this. Empty: any weather.
    pub not_weather: String,
    /// It is used again this many minutes after the last use. 0: again when its effect ends.
    pub every_min: u64,
    /// It is not used while an event is on.
    pub skip_events: bool,
}

impl TotemRule {
    fn normalized(self) -> Self {
        let every_min = if self.every_min == 0 { 0 } else { self.every_min.clamp(MIN_TOTEM_EVERY_MIN, MAX_TOTEM_EVERY_MIN) };
        Self { name: self.name.trim().to_string(), not_weather: self.not_weather.trim().to_string(), every_min, ..self }
    }
}

/// The most totems the list keeps.
pub const MAX_TOTEMS: usize = 50;

/// One rule of the rod swapper: the rod to hold while its conditions hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RodRule {
    /// The rod's exact name, as its Equipment Bag card is named, such as "Rod of the Depths".
    pub rod: String,
    /// When in the day the rule holds.
    pub time: TimeOfDay,
    /// The rule holds only while the weather is this. Empty: any weather.
    pub weather: String,
    /// The rule holds only while a server event is on.
    pub event_only: bool,
    /// When several rules hold, each with a time here, the rods take turns, each kept this many minutes.
    /// 0: no turns.
    pub every_min: u64,
}

impl RodRule {
    fn normalized(self) -> Self {
        Self { rod: self.rod.trim().to_string(), weather: self.weather.trim().to_string(), every_min: self.every_min.min(MAX_ROD_EVERY_MIN), ..self }
    }
}

/// Reel settings for one rod, used while that rod is equipped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RodProfile {
    /// The rod's name, such as "Castbound". Matched without regard to case, and a hotbar name with enchant
    /// words in front ("Clever Wise Pinion's Aria") still matches.
    pub rod: String,
    /// Perfect catch on or off for this rod. `None` uses the config's setting.
    pub perfect_catch: Option<bool>,
    /// Which attacks on the bar are dodged with this rod.
    pub attacks: AttackMode,
}

impl RodProfile {
    fn normalized(self) -> Self {
        Self { rod: self.rod.trim().to_string(), ..self }
    }

    /// What the profile changes in the reel.
    pub fn reel(&self) -> ReelProfile {
        ReelProfile { perfect_catch: self.perfect_catch, attacks: self.attacks }
    }

    /// For the log: "perfect catch on, attacks only deadly".
    pub fn describe(&self) -> String {
        let perfect = match self.perfect_catch {
            None => "perfect catch as the config",
            Some(true) => "perfect catch on",
            Some(false) => "perfect catch off",
        };
        format!("{perfect}, {}", self.attacks.label())
    }

    /// The profiles a new settings file starts with. Castbound loses its slashing and drops to -0.15 control
    /// if the fish ever leaves the bar during a Perfect Catch (fischipedia.org/wiki/Castbound), so it keeps
    /// Perfect catch on and does not leave the fish to dodge an attack that only costs some progress.
    pub fn defaults() -> Vec<RodProfile> {
        vec![RodProfile { rod: "Castbound".into(), perfect_catch: Some(true), attacks: AttackMode::OnlyDeadly }]
    }
}

/// The first profile for the equipped rod, if any. The rod name may carry enchant words in front of the
/// profile's name; the longest profile name that matches wins, as with the owned rods.
pub fn rod_profile_for<'a>(profiles: &'a [RodProfile], rod: &str) -> Option<&'a RodProfile> {
    let names: Vec<String> = profiles.iter().map(|profile| profile.rod.trim().to_string()).filter(|name| !name.is_empty()).collect();
    let matched = crate::rod::owned_rod(rod, Some(&names))?.to_lowercase();
    profiles.iter().find(|profile| profile.rod.trim().to_lowercase() == matched)
}

/// The most rod profiles kept.
pub const MAX_ROD_PROFILES: usize = 30;

/// The most rules the rod swapper keeps.
pub const MAX_ROD_RULES: usize = 30;
/// The longest a rod is kept before the next one's turn, in minutes.
pub const MAX_ROD_EVERY_MIN: u64 = 120;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub active: ConfigName,
    #[serde(alias = "normal")]
    pub dynamic: Config,
    #[serde(alias = "tryhard")]
    pub precise: Config,
    /// The Precise config has had the 2026-12-19 reel values offered: a file from before then, still on the old
    /// preset (aggressiveness 0.8, latency 40 ms), is moved to the new one once. Missing in old files, so false.
    #[serde(default)]
    pub precise_tuned: bool,
    pub hotkey: FunctionKey,
    pub export_hotkey: FunctionKey,
    pub always_on_top: bool,
    /// The light palette instead of the dark one.
    pub light_mode: bool,
    /// Slides, fades and the theme wipe finish at once.
    pub reduce_motion: bool,
    /// Writes every step (each aim, click and read) to macro.log and shows all of it on the Log tab.
    pub debug_mode: bool,
    /// Shows the Advanced tab and the rod's stats on the Main tab.
    pub advanced_mode: bool,
    pub auto_aquarium: bool,
    /// Each feeding buys one of every shop food and uses what it bought. This spends C$.
    pub aquarium_buy_food: bool,
    /// An extra offsets source tried first. Empty means off.
    pub offsets_custom_url: String,
    /// On by default since 0.3.5, when it was the only source with the public build. A new name, so a saved
    /// `false` from the old opt-in default does not keep it off.
    #[serde(rename = "offsets_openmacro_on")]
    pub offsets_openmacro: bool,
    /// Lurebound looks for a new build's offsets in the running game when no site has them.
    pub offset_finder: bool,
    /// The Discord webhook the pings go to. Empty means off.
    pub discord_webhook: Secret,
    /// The Discord user to mention on a hunt and on a rare catch: digits only. Empty mentions nobody.
    pub discord_ping_user_id: String,
    pub ping_hunts: bool,
    pub ping_events: bool,
    pub ping_rare_catches: bool,
    /// A catch at "1 in this many" or rarer is a rare catch.
    pub rare_chance: u64,
    pub ping_session_summary: bool,
    /// Pings when the macro stops by itself or catches nothing for a while.
    pub ping_stops: bool,
    /// The fish counted on the Main tab. Empty: none.
    pub target_fish: String,
    /// Pings each time this many of them are caught. 0: never.
    pub target_goal: u32,
    /// How far ahead of a swimming fish the harpoon aims, in milliseconds.
    #[serde(alias = "spear_lead_ms")]
    pub harpoon_lead_ms: u64,
    /// How long the harpoon rests after a hunt before it looks for the next fish, in milliseconds.
    #[serde(alias = "spear_rest_ms")]
    pub harpoon_rest_ms: u64,
    /// Roaming fish rarities the harpoon never shoots, by their folder names.
    #[serde(alias = "spear_skip_rarities")]
    pub harpoon_skip_rarities: Vec<String>,
    /// Which fish the harpoon goes for when several are in view. Old files without it go for the nearest.
    pub harpoon_target: HarpoonTarget,
    /// How long the cursor glides onto a new PULL button in the harpoon minigame, in milliseconds.
    pub harpoon_travel_ms: u64,
    /// Fish the harpoon shoots first when they are in view and in range, by bestiary name. Empty shoots as the
    /// Target row says.
    pub harpoon_priority_fish: Vec<String>,
    /// Uses the totems of `totems` from the hotbar between catches.
    pub auto_totem: bool,
    /// The single totem of old settings files; it loads into `totems` and is not written again.
    #[serde(skip_serializing)]
    pub totem_name: String,
    /// How often a totem whose effect the macro cannot see is used, in minutes.
    pub totem_every_min: u64,
    /// The totems to use, top first: when two are ready, the higher one goes. An old single `totem_name` loads
    /// as the first.
    pub totems: Vec<TotemRule>,
    /// Auto enchant stops at the first of these enchants, comma separated: "Storming, Sea King".
    pub enchant_targets: String,
    /// The most rolls one auto enchant run may use.
    pub enchant_max_rolls: u32,
    /// Refills the rod's Power with plain Enchant Relics between catches (Enchant Anywhere gamepass).
    pub auto_recharge: bool,
    /// The Power level, in percent, the rod is kept at or above.
    pub recharge_below: u8,
    /// Experimental: swaps the rod through the Equipment Bag between catches, by the rules of `rod_rules`.
    pub rod_swap: bool,
    /// The rod swapper's rules, top first: the first rule that holds names the rod.
    pub rod_rules: Vec<RodRule>,
    /// Reel settings per rod: Perfect catch and which attacks are dodged. A file without the list gets
    /// `RodProfile::defaults`; a saved list, even an empty one, is kept as it is.
    pub rod_profiles: Vec<RodProfile>,
    /// Experimental: auto appraise at the Appraiser NPC may be started from its section.
    pub auto_appraise: bool,
    /// Auto appraise stops when the held fish gets one of these mutations (picked from the known list).
    pub appraise_mutations: Vec<String>,
    /// More mutations to stop at, typed in, comma separated: "Clowned, Atlantean".
    pub appraise_custom_mutations: String,
    /// Auto appraise stops on a Shiny fish.
    pub appraise_stop_shiny: bool,
    /// Auto appraise stops on a Sparkling fish.
    pub appraise_stop_sparkling: bool,
    /// Auto appraise stops when the fish weighs this many kg or more. 0 is off.
    pub appraise_min_weight_kg: f32,
    /// The most C$ one auto appraise run may spend.
    pub appraise_cap: u64,
    /// The most appraisals one auto appraise run may pay for. 0 is no limit.
    pub appraise_max_tries: u32,
    /// Balances the Nuke minigame ("Balance The Nuke!") by tapping Q and E whenever it is on screen. On by
    /// default; a file from before it loads with it on.
    pub auto_nuke_balance: bool,
    /// Owner build: Roblox at high priority on the first CCD's CPUs, Lurebound on the last CCD's. Off by default.
    pub performance_boost: bool,
    /// Owner build, with the boost on: the busiest Roblox thread gets one physical core of its own.
    pub split_roblox_threads: bool,
    /// Which fold-out sections of the Settings tab are open.
    pub sections_open: SectionsOpen,
}

/// The open or closed state of the Settings tab's fold-out sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SectionsOpen {
    pub fishing: bool,
    pub aquarium: bool,
    pub totem: bool,
    pub alerts: bool,
    pub app: bool,
    #[serde(alias = "spear")]
    pub harpoon: bool,
    pub rod_swap: bool,
    pub rod_profiles: bool,
    pub appraise: bool,
    /// Logs and performance.
    pub tools: bool,
    /// Auto rod recharge, on the Rod tab.
    pub recharge: bool,
    /// The owner's test buttons, on the Rod tab.
    pub tests: bool,
}

impl Settings {
    /// Every setting back to how it comes out of the box. Which sections are open, and light or dark, are kept.
    pub fn reset_all(&mut self) {
        *self = Settings { sections_open: self.sections_open, light_mode: self.light_mode, reduce_motion: self.reduce_motion, ..Settings::default() };
    }
}

impl Default for SectionsOpen {
    fn default() -> Self {
        SectionsOpen { fishing: true, aquarium: false, totem: false, alerts: false, app: false, harpoon: false, rod_swap: false, rod_profiles: false, appraise: false, tools: false, recharge: false, tests: false }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Rod,
            active: ConfigName::Dynamic,
            dynamic: Config::dynamic(),
            precise: Config::precise(),
            precise_tuned: true,
            hotkey: FunctionKey::F1,
            export_hotkey: FunctionKey::F8,
            always_on_top: true,
            light_mode: false,
            reduce_motion: false,
            debug_mode: false,
            advanced_mode: false,
            auto_aquarium: false,
            aquarium_buy_food: false,
            offsets_custom_url: String::new(),
            offsets_openmacro: true,
            offset_finder: true,
            discord_webhook: Secret::default(),
            discord_ping_user_id: String::new(),
            ping_hunts: true,
            ping_events: false,
            ping_rare_catches: true,
            rare_chance: DEFAULT_RARE_CHANCE,
            ping_session_summary: false,
            ping_stops: true,
            target_fish: String::new(),
            target_goal: 0,
            harpoon_lead_ms: DEFAULT_HARPOON_LEAD_MS,
            harpoon_rest_ms: DEFAULT_HARPOON_REST_MS,
            harpoon_skip_rarities: Vec::new(),
            harpoon_target: HarpoonTarget::Nearest,
            harpoon_travel_ms: DEFAULT_HARPOON_TRAVEL_MS,
            harpoon_priority_fish: Vec::new(),
            auto_totem: false,
            totem_name: String::new(),
            totem_every_min: DEFAULT_TOTEM_EVERY_MIN,
            totems: Vec::new(),
            enchant_targets: String::new(),
            enchant_max_rolls: DEFAULT_ENCHANT_ROLLS,
            auto_recharge: false,
            recharge_below: DEFAULT_RECHARGE_BELOW,
            rod_swap: false,
            rod_rules: Vec::new(),
            rod_profiles: RodProfile::defaults(),
            auto_appraise: false,
            appraise_mutations: Vec::new(),
            appraise_custom_mutations: String::new(),
            appraise_stop_shiny: false,
            appraise_stop_sparkling: false,
            appraise_min_weight_kg: 0.0,
            appraise_cap: DEFAULT_APPRAISE_CAP,
            appraise_max_tries: DEFAULT_APPRAISE_TRIES,
            auto_nuke_balance: true,
            performance_boost: false,
            split_roblox_threads: false,
            sections_open: SectionsOpen::default(),
        }
    }
}

impl Settings {
    pub fn active_config(&self) -> &Config {
        match self.active {
            ConfigName::Dynamic => &self.dynamic,
            ConfigName::Precise => &self.precise,
        }
    }

    /// The same settings with every value inside its limits.
    fn normalized(mut self) -> Settings {
        // A settings file from before the totem list had one totem name; it becomes the list's first totem.
        if self.totems.is_empty() && !self.totem_name.trim().is_empty() {
            self.totems.push(TotemRule { name: self.totem_name.trim().to_string(), ..TotemRule::default() });
        }
        self.totem_name.clear();
        self.totems.truncate(MAX_TOTEMS);
        let totems = std::mem::take(&mut self.totems).into_iter().map(TotemRule::normalized).collect();
        self.rod_rules.truncate(MAX_ROD_RULES);
        let rod_rules = std::mem::take(&mut self.rod_rules).into_iter().map(RodRule::normalized).collect();
        self.rod_profiles.truncate(MAX_ROD_PROFILES);
        let rod_profiles = std::mem::take(&mut self.rod_profiles).into_iter().map(RodProfile::normalized).collect();
        Settings {
            totems,
            rod_rules,
            rod_profiles,
            dynamic: with_style(self.dynamic.normalized(), ConfigName::Dynamic),
            precise: with_style(self.precise.normalized(), ConfigName::Precise),
            offsets_custom_url: self.offsets_custom_url.trim().to_string(),
            discord_webhook: Secret(self.discord_webhook.0.trim().to_string()),
            discord_ping_user_id: self.discord_ping_user_id.chars().filter(char::is_ascii_digit).collect(),
            rare_chance: self.rare_chance.clamp(MIN_RARE_CHANCE, MAX_RARE_CHANCE),
            target_fish: self.target_fish.trim().to_string(),
            target_goal: self.target_goal.min(MAX_TARGET_GOAL),
            harpoon_lead_ms: self.harpoon_lead_ms.min(MAX_HARPOON_LEAD_MS),
            harpoon_rest_ms: self.harpoon_rest_ms.clamp(MIN_HARPOON_REST_MS, MAX_HARPOON_REST_MS),
            harpoon_travel_ms: self.harpoon_travel_ms.min(MAX_HARPOON_TRAVEL_MS),
            harpoon_priority_fish: tidy_names(self.harpoon_priority_fish),
            totem_every_min: self.totem_every_min.clamp(MIN_TOTEM_EVERY_MIN, MAX_TOTEM_EVERY_MIN),
            enchant_max_rolls: self.enchant_max_rolls.clamp(MIN_ENCHANT_ROLLS, MAX_ENCHANT_ROLLS),
            recharge_below: self.recharge_below.clamp(MIN_RECHARGE_BELOW, MAX_RECHARGE_BELOW),
            appraise_mutations: tidy_names(self.appraise_mutations),
            appraise_min_weight_kg: if self.appraise_min_weight_kg.is_finite() { self.appraise_min_weight_kg.clamp(0.0, MAX_APPRAISE_WEIGHT_KG) } else { 0.0 },
            appraise_cap: self.appraise_cap.clamp(MIN_APPRAISE_CAP, MAX_APPRAISE_CAP),
            appraise_max_tries: self.appraise_max_tries.clamp(MIN_APPRAISE_TRIES, MAX_APPRAISE_TRIES),
            ..self
        }
    }

    /// Reads `settings.json` in `dir`. A missing file gives the defaults and writes nothing.
    /// A file that cannot be used is moved aside as `settings.json.bad` and the defaults are used.
    pub fn load_from(dir: &Path) -> Settings {
        let path = dir.join(FILE_NAME);
        let problem = match fs::read_to_string(&path) {
            Ok(text) => match parse(&text) {
                Ok(settings) => return settings,
                Err(error) => {
                    if let Some((settings, dropped)) = salvage(&text) {
                        log::warn!("Settings: {} could not be read and went back to normal, the rest is kept ({error})", dropped.join(", "));
                        let _ = fs::copy(&path, dir.join(BAD_FILE_NAME));
                        return settings;
                    }
                    error.to_string()
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Settings::default(),
            Err(error) => error.to_string(),
        };
        set_aside(dir, &problem);
        Settings::default()
    }

    /// Writes `settings.json` in `dir` by way of a temporary file, so the old file is whole until the new one is.
    pub fn save_to(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let temp = dir.join(TEMP_FILE_NAME);
        fs::write(&temp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&temp, dir.join(FILE_NAME))
    }
}

/// Names trimmed, empty ones dropped and repeats (in any case) left out, in their order.
fn tidy_names(names: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names.into_iter().map(|name| name.trim().to_string()).filter(|name| !name.is_empty()) {
        if !kept.iter().any(|seen| seen.eq_ignore_ascii_case(&name)) {
            kept.push(name);
        }
    }
    kept
}

/// The config with the reel style its name fixes, whatever was saved.
fn with_style(mut config: Config, name: ConfigName) -> Config {
    config.reel.style = name.reel_style();
    config
}

fn parse(text: &str) -> serde_json::Result<Settings> {
    let json = text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text);
    serde_json::from_str::<Settings>(json).map(Settings::normalized).map(tune_precise)
}

/// The settings of a file with some values that cannot be used, such as one from a newer version: every value that
/// can be read is kept, and the names of the others are returned. None when the file is not a JSON object.
fn salvage(text: &str) -> Option<(Settings, Vec<String>)> {
    use serde_json::Value;
    let Value::Object(saved) = serde_json::from_str(text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text)).ok()? else { return None };
    let Value::Object(mut kept) = serde_json::to_value(Settings::default()).ok()? else { return None };
    let mut dropped = Vec::new();
    for (name, value) in saved {
        let old = kept.insert(name.clone(), value);
        if serde_json::from_value::<Settings>(Value::Object(kept.clone())).is_err() {
            match old {
                Some(old) => kept.insert(name.clone(), old),
                None => kept.remove(&name),
            };
            dropped.push(name);
        }
    }
    let settings = serde_json::from_value::<Settings>(Value::Object(kept)).ok()?;
    Some((tune_precise(settings.normalized()), dropped))
}

/// Moves a Precise config still on the old preset's reel values to the new preset's, once. A config the player
/// changed is left alone.
fn tune_precise(mut settings: Settings) -> Settings {
    if settings.precise_tuned {
        return settings;
    }
    let reel = &mut settings.precise.reel;
    let old = (reel.aggressiveness - 0.8).abs() < 1e-4 && reel.latency_ms == 40 && (reel.edge_margin - 0.14).abs() < 1e-4;
    if old {
        let new = Config::precise().reel;
        (reel.aggressiveness, reel.latency_ms) = (new.aggressiveness, new.latency_ms);
        log::info!("Precise config moved to the tuned reel values: aggressiveness {}, latency {} ms", new.aggressiveness, new.latency_ms);
    }
    settings.precise_tuned = true;
    settings
}

/// Moves an unusable settings file out of the way and says so in the log.
fn set_aside(dir: &Path, problem: &str) {
    match fs::rename(dir.join(FILE_NAME), dir.join(BAD_FILE_NAME)) {
        Ok(()) => log::warn!("{FILE_NAME} could not be used ({problem}). It was renamed to {BAD_FILE_NAME} and the defaults are used."),
        Err(error) => log::warn!("{FILE_NAME} could not be used ({problem}) and could not be renamed ({error}). The defaults are used."),
    }
}

/// The folder for settings, logs and dumps: `%APPDATA%\fisch-macro`.
pub fn default_dir() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(app_data) => PathBuf::from(app_data).join(APP_FOLDER),
        None => PathBuf::from(APP_FOLDER),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_precise_preset_is_moved_to_the_tuned_values_once_and_a_changed_one_is_kept() {
        let old = r#"{"precise":{"reel":{"style":"Precise","perfect_catch":false,"aggressiveness":0.8,"latency_ms":40,"edge_margin":0.14}}}"#;
        let tuned = parse(old).unwrap();
        assert_eq!((tuned.precise.reel.aggressiveness, tuned.precise.reel.latency_ms), (0.65, 30));
        assert!(tuned.precise_tuned);
        let mine = r#"{"precise":{"reel":{"style":"Precise","perfect_catch":false,"aggressiveness":0.9,"latency_ms":40,"edge_margin":0.14}}}"#;
        assert_eq!(parse(mine).unwrap().precise.reel.aggressiveness, 0.9);
        // Once tuned, the player may go back to the old values.
        let again = r#"{"precise_tuned":true,"precise":{"reel":{"style":"Precise","perfect_catch":false,"aggressiveness":0.8,"latency_ms":40,"edge_margin":0.14}}}"#;
        assert_eq!(parse(again).unwrap().precise.reel.aggressiveness, 0.8);
    }

    /// A folder of its own for one test, removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("fisch-macro-settings-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            TempDir(dir)
        }

        fn with_file(name: &str, text: &str) -> Self {
            let dir = TempDir::new(name);
            fs::create_dir_all(&dir.0).unwrap();
            fs::write(dir.0.join(FILE_NAME), text).unwrap();
            dir
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn function_keys_have_their_virtual_keys_and_labels() {
        assert_eq!(FunctionKey::F1.vk(), 0x70);
        assert_eq!(FunctionKey::F8.vk(), 0x77);
        assert_eq!(FunctionKey::F12.vk(), 0x7B);
        assert_eq!(FunctionKey::F8.label(), "F8");
        assert_eq!(FunctionKey::F12.label(), "F12");
    }

    #[test]
    fn the_dynamic_defaults_are_the_documented_ones() {
        let normal = Config::dynamic();
        assert_eq!(normal.cast_mode, CastMode::Short);
        assert_eq!(normal.cast_power_custom, 96.0);
        assert!(normal.cast_on_timeout);
        assert_eq!((normal.cast_timeout_ms, normal.pre_cast_delay_ms, normal.post_cast_delay_ms), (15_000, 0, 150));
        assert_eq!(normal.completion_threshold, 99.7);
        assert_eq!(normal.fishing_action_delay_ms, 1);
        assert_eq!((normal.shake_mode, normal.shake_interval_ms), (ShakeMode::Enter, 25));
        let reel = ReelSettings {
            style: ReelStyle::Dynamic,
            perfect_catch: false,
            aggressiveness: 0.5,
            latency_ms: 40,
            edge_margin: 0.10,
        };
        assert_eq!(normal.reel, reel);
        assert_eq!(Config::default(), normal);
    }

    #[test]
    fn the_precise_defaults_are_the_documented_ones() {
        let tryhard = Config::precise();
        assert_eq!(tryhard.cast_mode, CastMode::Custom);
        assert_eq!(tryhard.cast_power_custom, 5.0);
        assert_eq!(tryhard.fishing_action_delay_ms, 0);
        assert_eq!(tryhard.shake_mode, ShakeMode::Enter);
        let reel = ReelSettings {
            style: ReelStyle::Precise,
            perfect_catch: false,
            aggressiveness: 0.65,
            latency_ms: 30,
            edge_margin: 0.14,
        };
        assert_eq!(tryhard.reel, reel);
        let shared = Config { cast_mode: CastMode::Short, cast_power_custom: 96.0, fishing_action_delay_ms: 1, ..tryhard };
        assert_eq!(Config { reel: Config::dynamic().reel, ..shared }, Config::dynamic());
    }

    #[test]
    fn the_settings_defaults_are_the_documented_ones() {
        let settings = Settings::default();
        assert_eq!(settings.active, ConfigName::Dynamic);
        assert_eq!((settings.hotkey, settings.export_hotkey), (FunctionKey::F1, FunctionKey::F8));
        assert!(settings.always_on_top);
        assert!(!settings.auto_aquarium);
        assert!(!settings.aquarium_buy_food);
        assert_eq!(settings.offsets_custom_url, "");
        assert!(settings.offsets_openmacro);
        assert_eq!(settings.active_config(), &Config::dynamic());
        let tryhard = Settings { active: ConfigName::Precise, ..settings };
        assert_eq!(tryhard.active_config(), &Config::precise());
    }

    #[test]
    fn changed_settings_survive_a_save_and_load() {
        let dir = TempDir::new("round-trip");
        let mut settings = Settings { active: ConfigName::Precise, hotkey: FunctionKey::F4, always_on_top: false, ..Settings::default() };
        settings.precise.shake_mode = ShakeMode::Click;
        settings.save_to(&dir.0).unwrap();
        assert_eq!(Settings::load_from(&dir.0), settings);
        assert!(!dir.0.join(TEMP_FILE_NAME).exists());
    }

    #[test]
    fn a_save_replaces_the_file_that_was_there() {
        let dir = TempDir::new("replace");
        Settings::default().save_to(&dir.0).unwrap();
        let changed = Settings { aquarium_buy_food: true, ..Settings::default() };
        changed.save_to(&dir.0).unwrap();
        assert_eq!(Settings::load_from(&dir.0), changed);
    }

    #[test]
    fn the_file_is_pretty_json_with_the_documented_names() {
        let dir = TempDir::new("format");
        Settings::default().save_to(&dir.0).unwrap();
        let text = fs::read_to_string(dir.0.join(FILE_NAME)).unwrap();
        assert!(text.contains('\n'));
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["active"], "dynamic");
        assert_eq!(json["hotkey"], "F1");
        assert_eq!(json["export_hotkey"], "F8");
        assert_eq!(json["dynamic"]["cast_mode"], "short");
        assert_eq!(json["precise"]["cast_mode"], "custom");
        assert_eq!(json["dynamic"]["shake_mode"], "enter");
        assert_eq!(json["dynamic"]["reel"]["latency_ms"], 40);
        assert_eq!(json["offsets_custom_url"], "");
        assert_eq!(json["offsets_openmacro_on"], true);
        assert!(json.get("offsets_openmacro").is_none());
    }

    #[test]
    fn missing_keys_take_their_defaults() {
        let dir = TempDir::with_file("partial", r#"{"active":"precise","dynamic":{"cast_mode":"custom"}}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.active, ConfigName::Precise);
        assert_eq!(loaded.dynamic.cast_mode, CastMode::Custom);
        assert_eq!(loaded.dynamic.shake_interval_ms, 25);
        assert_eq!(loaded.precise, Config::precise());
        assert_eq!((loaded.hotkey, loaded.export_hotkey), (FunctionKey::F1, FunctionKey::F8));
        assert!(loaded.always_on_top);
        assert!(!loaded.auto_aquarium);
        assert!(!loaded.aquarium_buy_food);
        assert_eq!(loaded.offsets_custom_url, "");
        assert!(loaded.offsets_openmacro);
    }

    #[test]
    fn given_the_old_opt_in_off_saved_when_loaded_then_openmacro_is_on() {
        let dir = TempDir::with_file("openmacro", r#"{"offsets_openmacro":false}"#);
        assert!(Settings::load_from(&dir.0).offsets_openmacro);
        let dir = TempDir::with_file("openmacro-off", r#"{"offsets_openmacro_on":false}"#);
        assert!(!Settings::load_from(&dir.0).offsets_openmacro);
    }

    #[test]
    fn the_harpoon_defaults_are_rod_mode_and_the_documented_numbers() {
        let settings = Settings::default();
        assert_eq!(settings.mode, Mode::Rod);
        assert_eq!((settings.harpoon_lead_ms, settings.harpoon_rest_ms), (250, 5_200));
        assert!(!settings.sections_open.harpoon);
    }

    #[test]
    fn an_old_settings_file_loads_in_rod_mode() {
        let dir = TempDir::with_file("old-mode", r#"{"active":"precise","sections_open":{"fishing":false}}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.mode, Mode::Rod);
        assert_eq!((loaded.harpoon_lead_ms, loaded.harpoon_rest_ms), (250, 5_200));
        assert!(!loaded.sections_open.harpoon);
        let dir = TempDir::with_file("harpoon-mode", r#"{"mode":"harpoon"}"#);
        assert_eq!(Settings::load_from(&dir.0).mode, Mode::Harpoon);
    }

    #[test]
    fn the_shoot_first_list_is_empty_by_default_and_in_old_files_and_survives_a_load() {
        assert!(Settings::default().harpoon_priority_fish.is_empty());
        let dir = TempDir::with_file("old-priority", r#"{"mode":"harpoon","harpoon_target":"rarest"}"#);
        assert!(Settings::load_from(&dir.0).harpoon_priority_fish.is_empty());
        let dir = TempDir::with_file("priority", r#"{"mode":"harpoon","harpoon_priority_fish":["Scalloped Hammerhead"," Cod ","cod",""]}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_priority_fish, vec!["Scalloped Hammerhead".to_string(), "Cod".to_string()]);
    }

    #[test]
    fn the_harpoon_target_is_nearest_by_default_and_in_old_files_and_rarest_survives_a_load() {
        assert_eq!(Settings::default().harpoon_target, HarpoonTarget::Nearest);
        let dir = TempDir::with_file("old-target", r#"{"mode":"harpoon","harpoon_lead_ms":300}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_target, HarpoonTarget::Nearest);
        let dir = TempDir::with_file("rarest-target", r#"{"mode":"harpoon","harpoon_target":"rarest"}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_target, HarpoonTarget::Rarest);
        let json = serde_json::to_value(Settings { harpoon_target: HarpoonTarget::Rarest, ..Settings::default() }).unwrap();
        assert_eq!(json["harpoon_target"], "rarest");
    }

    #[test]
    fn the_travel_time_is_10_ms_by_default_and_in_old_files_and_is_clamped_to_200() {
        assert_eq!(Settings::default().harpoon_travel_ms, 10);
        let dir = TempDir::with_file("old-travel", r#"{"mode":"harpoon"}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_travel_ms, 10);
        let dir = TempDir::with_file("travel-high", r#"{"harpoon_travel_ms":5000}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_travel_ms, MAX_HARPOON_TRAVEL_MS);
        let dir = TempDir::with_file("travel-zero", r#"{"harpoon_travel_ms":0}"#);
        assert_eq!(Settings::load_from(&dir.0).harpoon_travel_ms, 0);
    }

    #[test]
    fn the_harpoon_numbers_are_clamped_into_their_limits() {
        let dir = TempDir::with_file("harpoon-clamp", r#"{"harpoon_lead_ms":99999,"harpoon_rest_ms":1}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!((loaded.harpoon_lead_ms, loaded.harpoon_rest_ms), (MAX_HARPOON_LEAD_MS, MIN_HARPOON_REST_MS));
        let dir = TempDir::with_file("harpoon-clamp-high", r#"{"harpoon_lead_ms":0,"harpoon_rest_ms":99999}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!((loaded.harpoon_lead_ms, loaded.harpoon_rest_ms), (0, MAX_HARPOON_REST_MS));
    }

    #[test]
    fn a_key_missing_inside_a_config_takes_the_dynamic_default() {
        let dir = TempDir::with_file("partial-config", r#"{"precise":{"shake_mode":"click","reel":{"edge_margin":0.2}}}"#);
        let loaded = Settings::load_from(&dir.0);
        let normal = Config::dynamic();
        let reel = ReelSettings { edge_margin: 0.2, style: ReelStyle::Precise, ..normal.reel };
        assert_eq!(loaded.precise, Config { shake_mode: ShakeMode::Click, reel, ..normal });
    }

    #[test]
    fn no_file_gives_the_defaults_and_creates_nothing() {
        let dir = TempDir::new("missing");
        assert_eq!(Settings::load_from(&dir.0), Settings::default());
        assert!(!dir.0.exists());
    }

    #[test]
    fn a_file_that_is_not_json_is_set_aside() {
        let dir = TempDir::with_file("broken", "this is not json");
        assert_eq!(Settings::load_from(&dir.0), Settings::default());
        assert!(!dir.0.join(FILE_NAME).exists());
        assert!(dir.0.join(BAD_FILE_NAME).exists());
    }

    #[test]
    fn a_wrong_value_goes_back_to_normal_and_the_rest_is_kept() {
        let dir = TempDir::with_file("wrong-value", r#"{"light_mode":true,"hotkey":"F13","recharge_below":70}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded, Settings { light_mode: true, recharge_below: 70, ..Settings::default() });
        assert!(dir.0.join(BAD_FILE_NAME).exists());
    }

    #[test]
    fn a_byte_order_mark_does_not_spoil_the_file() {
        let dir = TempDir::with_file("mark", "\u{feff}{\"offsets_openmacro_on\":false}");
        assert!(!Settings::load_from(&dir.0).offsets_openmacro);
        assert!(dir.0.join(FILE_NAME).exists());
    }

    #[test]
    fn values_above_their_limits_are_brought_down() {
        let mut config = Config { cast_power_custom: 150.0, completion_threshold: 120.0, cast_timeout_ms: 1000, ..Config::dynamic() };
        config.reel.aggressiveness = 2.0;
        config.reel.edge_margin = 0.9;
        let config = config.normalized();
        assert_eq!(config.cast_power_custom, 100.0);
        assert_eq!(config.completion_threshold, 100.0);
        assert_eq!(config.cast_timeout_ms, 5000);
        assert_eq!(config.reel.aggressiveness, 1.0);
        assert_eq!(config.reel.edge_margin, 0.5);
    }

    #[test]
    fn values_below_their_limits_are_brought_up() {
        let config = Config { cast_power_custom: 0.0, completion_threshold: 3.0, shake_interval_ms: 0, ..Config::dynamic() };
        let config = config.normalized();
        assert_eq!(config.cast_power_custom, 1.0);
        assert_eq!(config.completion_threshold, 50.0);
        assert_eq!(config.shake_interval_ms, 1);
    }

    #[test]
    fn a_value_that_is_not_a_number_becomes_the_default() {
        let config = Config { cast_power_custom: f32::NAN, completion_threshold: f32::NAN, ..Config::dynamic() }.normalized();
        assert_eq!(config.cast_power_custom, 96.0);
        assert_eq!(config.completion_threshold, 99.7);
    }

    #[test]
    fn numbers_far_too_large_are_clamped_and_not_rejected() {
        let text = r#"{"dynamic":{"cast_timeout_ms":99999999999,"pre_cast_delay_ms":99999999999,
            "post_cast_delay_ms":99999999999,"shake_interval_ms":99999999999,"fishing_action_delay_ms":99999999999,
            "completion_threshold":1.0,"reel":{"latency_ms":99999999999}}}"#;
        let dir = TempDir::with_file("huge", text);
        let normal = Settings::load_from(&dir.0).dynamic;
        assert_eq!(normal.cast_timeout_ms, 120_000);
        assert_eq!((normal.pre_cast_delay_ms, normal.post_cast_delay_ms), (10_000, 10_000));
        assert_eq!(normal.shake_interval_ms, 1_000);
        assert_eq!(normal.fishing_action_delay_ms, 1_000);
        assert_eq!(normal.completion_threshold, 50.0);
        assert_eq!(normal.reel.latency_ms, 500);
        assert!(dir.0.join(FILE_NAME).exists());
    }

    #[test]
    fn an_old_file_with_the_tryhard_name_loads_as_precise() {
        let dir = TempDir::with_file("old-tryhard", r#"{"active":"tryhard","tryhard":{"shake_mode":"click"}}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.active, ConfigName::Precise);
        assert_eq!(loaded.precise.shake_mode, ShakeMode::Click);
        assert_eq!(loaded.precise.reel.style, ReelStyle::Precise);
    }

    #[test]
    fn an_old_normal_object_loads_into_dynamic() {
        let dir = TempDir::with_file("old-normal", r#"{"active":"normal","normal":{"cast_mode":"custom","shake_interval_ms":40}}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.active, ConfigName::Dynamic);
        assert_eq!(loaded.dynamic.cast_mode, CastMode::Custom);
        assert_eq!(loaded.dynamic.shake_interval_ms, 40);
        assert_eq!(loaded.precise, Config::precise());
    }

    #[test]
    fn a_saved_reel_style_that_does_not_match_the_config_is_corrected() {
        let text = r#"{"dynamic":{"reel":{"style":"Precise"}},"precise":{"reel":{"style":"Dynamic"}}}"#;
        let dir = TempDir::with_file("style-mismatch", text);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.dynamic.reel.style, ReelStyle::Dynamic);
        assert_eq!(loaded.precise.reel.style, ReelStyle::Precise);
    }

    #[test]
    fn the_cast_threshold_follows_the_cast_mode() {
        let perfect = Config { cast_mode: CastMode::Perfect, ..Config::dynamic() };
        assert_eq!(perfect.cast_threshold(), 96.0);
        assert_eq!(Config::dynamic().cast_threshold(), 28.0);
        assert_eq!(Config::precise().cast_threshold(), 5.0);
        let wild = Config { cast_power_custom: 400.0, ..Config::precise() };
        assert_eq!(wild.cast_threshold(), 100.0);
        let low = Config { cast_power_custom: -3.0, ..Config::precise() };
        assert_eq!(low.cast_threshold(), 1.0);
    }

    #[test]
    fn the_custom_url_is_trimmed_on_load() {
        let dir = TempDir::with_file("url", r#"{"offsets_custom_url":"  https://example.invalid/{version}.json \t"}"#);
        assert_eq!(Settings::load_from(&dir.0).offsets_custom_url, "https://example.invalid/{version}.json");
    }

    #[test]
    fn the_offsets_settings_survive_a_save_and_load() {
        let dir = TempDir::new("offsets");
        let settings = Settings {
            offsets_custom_url: "https://example.invalid/{version}.json".into(),
            offsets_openmacro: true,
            ..Settings::default()
        };
        settings.save_to(&dir.0).unwrap();
        assert_eq!(Settings::load_from(&dir.0), settings);
    }

    #[test]
    fn given_fresh_settings_when_read_then_the_discord_defaults_are_the_documented_ones() {
        let settings = Settings::default();
        assert_eq!(settings.discord_webhook, Secret::default());
        assert_eq!(settings.discord_ping_user_id, "");
        assert!(settings.ping_hunts && settings.ping_rare_catches);
        assert!(!settings.ping_events && !settings.ping_session_summary);
        assert_eq!(settings.rare_chance, 50_000);
    }

    #[test]
    fn given_an_old_settings_file_without_discord_fields_when_loaded_then_they_take_their_defaults() {
        let old = r#"{"active":"precise","hotkey":"F4","always_on_top":false,"auto_aquarium":true,"aquarium_seconds":20,
            "offsets_custom_url":"","offsets_openmacro_on":true}"#;
        let dir = TempDir::with_file("before-discord", old);
        let loaded = Settings::load_from(&dir.0);
        let expected = Settings {
            active: ConfigName::Precise,
            hotkey: FunctionKey::F4,
            always_on_top: false,
            auto_aquarium: true,
            offsets_openmacro: true,
            ..Settings::default()
        };
        assert_eq!(loaded, expected);
        assert!(dir.0.join(FILE_NAME).exists(), "the old file is used, not set aside");
    }

    #[test]
    fn an_old_file_with_the_dropped_aquarium_timing_still_loads_and_the_setting_is_not_saved_again() {
        let dir = TempDir::with_file("timing", r#"{"aquarium_timing":"dynamic","aquarium_check_minutes":10,"aquarium_seconds":20,"aquarium_buy_food":true}"#);
        let loaded = Settings::load_from(&dir.0);
        assert!(loaded.aquarium_buy_food, "the rest of the file is kept");
        loaded.save_to(&dir.0).unwrap();
        let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.0.join(FILE_NAME)).unwrap()).unwrap();
        assert!(json.get("aquarium_timing").is_none() && json.get("aquarium_seconds").is_none());
    }

    #[test]
    fn given_discord_settings_when_saved_and_loaded_then_they_survive() {
        let dir = TempDir::new("discord");
        let settings = Settings {
            discord_webhook: Secret("https://discord.com/api/webhooks/123/abc".into()),
            discord_ping_user_id: "123456789012345678".into(),
            ping_hunts: false,
            ping_events: true,
            ping_rare_catches: false,
            rare_chance: 1_000,
            ping_session_summary: true,
            ..Settings::default()
        };
        settings.save_to(&dir.0).unwrap();
        assert_eq!(Settings::load_from(&dir.0), settings);
        let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.0.join(FILE_NAME)).unwrap()).unwrap();
        assert_eq!(json["discord_webhook"], "https://discord.com/api/webhooks/123/abc");
        assert_eq!(json["rare_chance"], 1_000);
    }

    #[test]
    fn given_untidy_discord_values_when_loaded_then_they_are_tidied() {
        let text = r#"{"discord_webhook":"  https://discord.com/api/webhooks/1/a \t","discord_ping_user_id":"<@12 34>","rare_chance":0}"#;
        let dir = TempDir::with_file("discord-untidy", text);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.discord_webhook.0, "https://discord.com/api/webhooks/1/a");
        assert_eq!(loaded.discord_ping_user_id, "1234");
        assert_eq!(loaded.rare_chance, MIN_RARE_CHANCE);
    }

    #[test]
    fn given_a_webhook_when_the_settings_are_printed_for_a_log_then_the_address_is_not_in_the_text() {
        let settings = Settings { discord_webhook: Secret("https://discord.com/api/webhooks/123/token".into()), ..Settings::default() };
        let printed = format!("{settings:?}");
        assert!(!printed.contains("webhooks/123") && !printed.contains("token"));
        assert!(printed.contains("Secret(set)"));
        assert!(format!("{:?}", Settings::default()).contains("Secret(empty)"));
    }

    #[test]
    fn the_default_folder_is_named_after_the_app() {
        assert!(default_dir().ends_with(APP_FOLDER));
    }

    #[test]
    fn reset_all_puts_every_setting_back_but_keeps_the_open_sections() {
        let mut settings = Settings { harpoon_rest_ms: 9_000, auto_totem: true, advanced_mode: true, ..Settings::default() };
        settings.dynamic.cast_timeout_ms = 1_234;
        settings.sections_open.totem = true;
        settings.reset_all();
        let mut expected = Settings::default();
        expected.sections_open.totem = true;
        assert_eq!(settings, expected);
    }

    #[test]
    fn each_config_has_its_own_normal() {
        assert_eq!(ConfigName::Dynamic.normal(), Config::dynamic());
        assert_eq!(ConfigName::Precise.normal(), Config::precise());
    }


    #[test]
    fn an_old_single_totem_loads_as_the_first_of_the_list_and_is_not_written_again() {
        let dir = TempDir::with_file("old-totem", r#"{"auto_totem":true,"totem_name":" Sundial Totem "}"#);
        let settings = Settings::load_from(&dir.0);
        assert_eq!(settings.totems, [TotemRule { name: "Sundial Totem".into(), ..TotemRule::default() }]);
        assert!(!serde_json::to_string(&settings).unwrap().contains("totem_name"));
        let rule = TotemRule { every_min: 100_000, not_weather: " Rain ".into(), ..TotemRule::default() }.normalized();
        assert_eq!((rule.every_min, rule.not_weather.as_str()), (MAX_TOTEM_EVERY_MIN, "Rain"));
        assert_eq!(TotemRule::default().normalized().every_min, 0, "0 stays: when its effect ends");
    }

    #[test]
    fn rod_profiles_start_with_castbound_and_a_saved_list_is_kept() {
        let castbound = RodProfile { rod: "Castbound".into(), perfect_catch: Some(true), attacks: AttackMode::OnlyDeadly };
        assert_eq!(Settings::default().rod_profiles, std::slice::from_ref(&castbound));
        let old = TempDir::with_file("rod-profiles-old", r#"{"auto_totem":true}"#);
        assert_eq!(Settings::load_from(&old.0).rod_profiles, [castbound], "a file without the list gets the defaults");
        let empty = TempDir::with_file("rod-profiles-empty", r#"{"rod_profiles":[]}"#);
        assert!(Settings::load_from(&empty.0).rod_profiles.is_empty(), "an emptied list stays empty");
        let saved = TempDir::with_file("rod-profiles", r#"{"rod_profiles":[{"rod":" Requiem ","attacks":"Ignore"},{"rod":"Noiseform","perfect_catch":false}]}"#);
        let loaded = Settings::load_from(&saved.0).rod_profiles;
        assert_eq!(loaded, [
            RodProfile { rod: "Requiem".into(), perfect_catch: None, attacks: AttackMode::Ignore },
            RodProfile { rod: "Noiseform".into(), perfect_catch: Some(false), attacks: AttackMode::DodgeAll },
        ]);
        let dir = TempDir::new("rod-profiles-round-trip");
        let settings = Settings { rod_profiles: loaded.clone(), ..Settings::default() };
        settings.save_to(&dir.0).unwrap();
        assert_eq!(Settings::load_from(&dir.0).rod_profiles, loaded);
    }

    #[test]
    fn a_rod_profile_matches_without_case_and_with_enchant_words_in_front() {
        let profiles = vec![
            RodProfile { rod: "".into(), ..RodProfile::default() },
            RodProfile { rod: "Aria".into(), attacks: AttackMode::Ignore, ..RodProfile::default() },
            RodProfile { rod: "Pinion's Aria".into(), perfect_catch: Some(true), ..RodProfile::default() },
            RodProfile { rod: "castbound".into(), attacks: AttackMode::OnlyDeadly, ..RodProfile::default() },
        ];
        assert_eq!(rod_profile_for(&profiles, "Castbound").map(|p| p.attacks), Some(AttackMode::OnlyDeadly));
        assert_eq!(rod_profile_for(&profiles, "Clever Wise Pinion's Aria").map(|p| p.rod.as_str()), Some("Pinion's Aria"));
        assert_eq!(rod_profile_for(&profiles, "pinion's aria").map(|p| p.rod.as_str()), Some("Pinion's Aria"));
        assert_eq!(rod_profile_for(&profiles, "Noiseform"), None);
        assert_eq!(rod_profile_for(&profiles, "Castbound Rod"), None, "a longer name is another rod");
        assert_eq!(rod_profile_for(&profiles, ""), None);
        assert_eq!(profiles[3].describe(), "perfect catch as the config, attacks only deadly");
    }

    #[test]
    fn the_rod_swapper_is_off_by_default_and_its_rules_load_tidied() {
        assert!(!Settings::default().rod_swap && Settings::default().rod_rules.is_empty());
        let dir = TempDir::with_file("rod-rules", r#"{"rod_swap":true,"rod_rules":[{"rod":" Rod of the Depths ","time":"Night","weather":" Rain ","event_only":true,"every_min":500},{"rod":"Trident Rod"}]}"#);
        let loaded = Settings::load_from(&dir.0);
        assert!(loaded.rod_swap);
        let first = RodRule { rod: "Rod of the Depths".into(), time: TimeOfDay::Night, weather: "Rain".into(), event_only: true, every_min: MAX_ROD_EVERY_MIN };
        assert_eq!(loaded.rod_rules, [first, RodRule { rod: "Trident Rod".into(), ..RodRule::default() }]);
        let old = TempDir::with_file("rod-rules-old", r#"{"auto_totem":true}"#);
        assert!(Settings::load_from(&old.0).rod_rules.is_empty(), "a file from before the swapper loads");
    }

    #[test]
    fn auto_appraise_is_off_by_default_and_an_old_file_loads_with_its_defaults() {
        let normal = Settings::default();
        assert!(!normal.auto_appraise && normal.appraise_mutations.is_empty() && normal.appraise_cap == DEFAULT_APPRAISE_CAP);
        let old = TempDir::with_file("appraise-old", r#"{"auto_totem":true}"#);
        let loaded = Settings::load_from(&old.0);
        assert_eq!((loaded.auto_appraise, loaded.appraise_max_tries, loaded.appraise_min_weight_kg), (false, DEFAULT_APPRAISE_TRIES, 0.0));
        let saved = TempDir::with_file(
            "appraise",
            r#"{"auto_appraise":true,"appraise_mutations":[" Albino ","albino","",  "Lunar"],"appraise_cap":0,"appraise_max_tries":9999,"appraise_min_weight_kg":-3}"#,
        );
        let loaded = Settings::load_from(&saved.0);
        assert!(loaded.auto_appraise);
        assert_eq!(loaded.appraise_mutations, ["Albino", "Lunar"]);
        assert_eq!((loaded.appraise_cap, loaded.appraise_max_tries, loaded.appraise_min_weight_kg), (MIN_APPRAISE_CAP, MAX_APPRAISE_TRIES, 0.0));
        assert_eq!(Settings { appraise_max_tries: 0, ..normal }.normalized().appraise_max_tries, 0, "0 tries is no limit and stays");
    }

    #[test]
    fn auto_nuke_balance_is_on_by_default_an_old_file_loads_it_on_and_off_is_kept() {
        assert!(Settings::default().auto_nuke_balance);
        let old = TempDir::with_file("nuke-old", r#"{"auto_totem":true}"#);
        assert!(Settings::load_from(&old.0).auto_nuke_balance, "a file from before the setting loads with it on");
        let off = TempDir::with_file("nuke-off", r#"{"auto_nuke_balance":false}"#);
        assert!(!Settings::load_from(&off.0).auto_nuke_balance);
    }

    #[test]
    fn proactive_mode_is_kept_and_old_files_keep_rod_and_harpoon() {
        let on = TempDir::with_file("proactive-on", r#"{"mode":"proactive"}"#);
        assert_eq!(Settings::load_from(&on.0).mode, Mode::Proactive);
        let rod = TempDir::with_file("proactive-rod", r#"{"mode":"rod"}"#);
        assert_eq!(Settings::load_from(&rod.0).mode, Mode::Rod);
        let harpoon = TempDir::with_file("proactive-harpoon", r#"{"mode":"harpoon"}"#);
        assert_eq!(Settings::load_from(&harpoon.0).mode, Mode::Harpoon);
        assert_eq!(Settings::default().mode, Mode::Rod);
    }

    #[test]
    fn a_settings_file_from_before_the_harpoon_rename_still_loads() {
        let dir = TempDir::with_file("old-spear-names", r#"{"mode":"spear","spear_lead_ms":300,"spear_rest_ms":6000,"spear_skip_rarities":["Trash"],"sections_open":{"spear":true}}"#);
        let loaded = Settings::load_from(&dir.0);
        assert_eq!(loaded.mode, Mode::Harpoon);
        assert_eq!((loaded.harpoon_lead_ms, loaded.harpoon_rest_ms), (300, 6_000));
        assert_eq!(loaded.harpoon_skip_rarities, vec!["Trash".to_string()]);
        assert!(loaded.sections_open.harpoon);
    }

}
