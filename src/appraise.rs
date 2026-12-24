// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto appraise: has the Appraiser NPC in Moosewood appraise the fish in hand again and again until it has a
//! mutation (or weight, Shiny, Sparkling) the player wants, the C$ cap or the most tries is reached, or anything
//! is not as expected.
//!
//! One appraisal is the NPC's own dialog: "Can you appraise this fish?", the NPC names the price ("Sure! That'll
//! cost 139 C$. Ready?"), then "Yes!". Appraising re-rolls the fish's weight and mutation and costs C$ (30% of the
//! fish's value, says the wiki). Shiny and Sparkling stay on a fish whatever happens.
//!
//! The dialog's options are a BillboardGui floating in the world (`PlayerGui.options`). Its rows are read from
//! memory and placed on the screen from the billboard's top-left corner, which the game keeps as a world point;
//! see [`crate::game`] for how that point is found and checked.
//!
//! Safety: only an option whose text is exactly the one wanted is clicked, at a point worked out again just
//! before the button goes down, with Roblox in front and the cursor where it was sent. One click per step, and
//! the next state must show within about two seconds, or the run stops. The inventory's own Appraise button and
//! anything that costs Robux are never touched. Every C$ paid is counted and logged.

use std::time::{Duration, Instant};

use crate::coords::{self, ScreenPoint};
use crate::input::{InputError, InputSink, Key};
use crate::instance::Rect;
use crate::window::GameWindow;

/// The main menu option that asks for an appraisal.
pub const ASK_OPTION: &str = "Can you appraise this fish?";
/// The start of the option for the next appraisal once one was paid, read live 2026-12-23: "Can you appraise it
/// again? [788 C$]". The option names the price itself.
pub const AGAIN_OPTION: &str = "Can you appraise it again?";
/// The option that pays.
pub const YES_OPTION: &str = "Yes!";
/// The option that backs out of paying.
pub const NO_OPTION: &str = "No";
/// The key of the Appraiser's ProximityPrompt (its KeyboardKeyCode reads 101, E), typed as a physical key.
pub const PROMPT_KEY: Key = Key::E;
/// How close the player must stand for the prompt to work: the prompt's MaxActivationDistance read from memory.
pub const PROMPT_REACH_STUDS: f32 = 7.0;
/// A run only starts this close to the Appraiser, in studs.
pub const NEAR_STUDS: f32 = 15.0;

/// The mutations the wiki lists for Fisch, offered in the Settings list. A fish's mutation is the first word of
/// the held fish's name, such as "Albino" in "Albino Trout".
pub const MUTATIONS: [&str; 33] = [
    "Albino",
    "Darkened",
    "Negative",
    "Glossy",
    "Bioluminescent",
    "Lunar",
    "Translucent",
    "Electric",
    "Hexed",
    "Silver",
    "Entrenched",
    "Frozen",
    "Mosaic",
    "Scorched",
    "Amber",
    "Abyssal",
    "Coral",
    "Decayed",
    "Gusty",
    "Poisoned",
    "Fossilized",
    "Vined",
    "Crimson",
    "Honey",
    "Midas",
    "Petrified",
    "Boreal",
    "Fallen",
    "Greedy",
    "Spirit",
    "Mourned",
    "Mythical",
    "Shrouded",
];

/// Words the game puts in front of a fish's display name before its mutation, as the inventory shows them:
/// "Shiny Sparkling Albino Scalloped Hammerhead", "Shiny Giant Soultorn Scalloped Hammerhead". They are skipped
/// when the mutation is looked for.
pub const NAME_PREFIXES: [&str; 4] = ["Shiny", "Sparkling", "Big", "Giant"];

/// The NPC's lines that mean the dialog is at its main menu, waiting for a question.
const MENU_LINES: [&str; 2] = ["Welcome! How can I help you?", "Is there anything else I can help you with?"];
/// The NPC's lines that mean an appraisal was refused (from the wiki and from play). Seen after "Yes!", the
/// run stops and nothing is counted as paid.
const REFUSALS: [&str; 5] =
    ["Are you trying to pull a fast one on me?", "This fish cannot be appraised.", "Uegh! Keep that one to yourself!", "I don't see a fish..", "I can only appraise fish."];

/// How long the next state may take to show after a click or key, before the run stops.
const STEP_WAIT: Duration = Duration::from_secs(2);
/// How long a run waits for Roblox to come to the front (Start is pressed in Lurebound, which is then in front).
const FRONT_WAIT: Duration = Duration::from_secs(20);
/// The dialog takes a little longer to open after the prompt key.
const OPEN_WAIT: Duration = Duration::from_secs(3);
/// After the appraisal is paid, the fish in hand is read again only after this long, so the new name is in.
const SETTLE: Duration = Duration::from_millis(1500);
/// How long the hand may be empty after an appraisal before the run stops.
const FISH_WAIT: Duration = Duration::from_secs(5);
/// The cursor rests on an option this long before the click, so Roblox sees it hover.
const HOVER: Duration = Duration::from_millis(200);
/// How long the button stays down.
const CLICK_HOLD: Duration = Duration::from_millis(60);
/// How far the cursor may be from the option when the button goes down, in pixels.
const CURSOR_SLACK: i32 = 3;
/// How far the option may have moved on the screen between aiming and the button going down, in pixels.
/// Further than this (the camera turned) and the click is not made.
const MOVE_SLACK: i32 = 8;
/// The click lands this far into the option's text row, as a share of its width (capped below), so it is on the
/// row's button and on the words, away from the edges.
const CLICK_INTO_ROW: f32 = 0.2;
/// How often a click aims anew at an option that still moves: a row grows while its text is typed out.
const AIMS: u32 = 6;
const CLICK_INTO_ROW_MAX_PX: f32 = 180.0;
/// How long the cursor rests before the click when it already waits on the option, and when it aims anew.
const PARKED_HOVER: Duration = Duration::from_millis(40);
const AIM_AGAIN_HOVER: Duration = Duration::from_millis(80);
/// How long a waiting cursor gives the option to slide under it, before it goes to the option instead.
const PARKED_WAIT: Duration = Duration::from_millis(500);
/// After an appraisal the dialog comes back by itself. Only when it has not after this long is E pressed.
const REOPEN_WAIT: Duration = Duration::from_millis(1500);
/// The click that finishes the Appraiser's line early is only made this soon after the new fish is seen. The menu
/// shows about 0.4 s after it, so the click can never land on an option whose price has not been read.
const SKIP_WITHIN: Duration = Duration::from_millis(150);
/// Between two clicks that finish a line.
const SKIP_GAP: Duration = Duration::from_millis(100);
/// Clicks that finish a line for each option taken: two on the player's own line, two on the Appraiser's answer.
const SKIPS: u32 = 2;
/// The menu goes away at once when an option takes a click. Still there without a break after this long: it missed.
const MISSED_AFTER: Duration = Duration::from_millis(1000);
/// So many missed clicks in a row end the run.
const MISSES: u32 = 4;

/// The held fish as the run sees it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeldFish {
    /// The tool's name, such as "Scalloped Hammerhead" or "Clowned Triggerfish".
    pub name: String,
    /// The mutation from the fish's info billboard: Some("") for a fish without one, None when the billboard
    /// could not be read (then the first word of `name` is used).
    pub mutation: Option<String>,
    /// The fish's weight in kg, None while it cannot be read.
    pub weight_kg: Option<f32>,
    /// Whether the fish is Shiny, None while it cannot be read.
    pub shiny: Option<bool>,
    /// Whether the fish is Sparkling, None while it cannot be read.
    pub sparkling: Option<bool>,
}

/// One row of the NPC's dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct DialogOption {
    /// The row's text, without the JSON brackets the game stores it in: "Can you appraise this fish?".
    pub text: String,
    /// The row's text label in viewport (GUI) pixels, None when its place on the screen cannot be worked out.
    pub rect: Option<Rect>,
}

/// The game as an appraise run sees it.
pub trait AppraiseGame {
    /// The fish in the character's hand. Some(None) for an empty hand, None when the hand cannot be read.
    fn held_fish(&mut self) -> Option<Option<HeldFish>>;
    /// How far the player stands from the Appraiser, in studs. None when either cannot be found.
    fn appraiser_distance(&mut self) -> Option<f32>;
    /// The NPC's speech line over its head, None when it cannot be read.
    fn speech(&mut self) -> Option<String>;
    /// The dialog's rows, top first. Empty while the dialog is closed.
    fn options(&mut self) -> Vec<DialogOption>;
    fn viewport(&mut self) -> Option<(f32, f32)>;
    /// The text of the game's own result popup (left of the screen, right after an appraisal: the weight change
    /// and the new mutation). Its place in memory is not known yet, so this reads None until it is mapped; when
    /// it reads, it confirms an appraisal as the info billboard over the fish does.
    fn appraise_result_popup(&mut self) -> Option<String> {
        None
    }
    /// Shown texts under PlayerGui that mention a weight ("kg") or a known mutation, each as "path: text" with
    /// player names taken out. Only logged, to find the result popup's place on the first live run.
    fn result_texts(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// How long after "Yes!" new weight and mutation texts are looked for and logged, and how often.
const POPUP_WATCH: Duration = Duration::from_secs(3);
const POPUP_SCAN_GAP: Duration = Duration::from_millis(500);

/// The search for the result popup after "Yes!": texts already shown before the payment are left out.
struct PopupWatch {
    until: Instant,
    next_scan: Instant,
    seen: std::collections::HashSet<String>,
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn AppraiseGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
}

/// What the player asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Goal {
    /// Mutations that end the run, matched as the whole first word(s) of the fish's name, in any case.
    pub mutations: Vec<String>,
    pub stop_shiny: bool,
    pub stop_sparkling: bool,
    /// Stops at this weight or more, in kg. 0 is off.
    pub min_weight_kg: f32,
    /// The most C$ the run may spend.
    pub cap: u64,
    /// The most appraisals the run may pay for. 0 is no limit.
    pub max_tries: u32,
}

impl Goal {
    /// Whether `tries` appraisals are all the run may pay for. A limit of 0 is none.
    fn out_of_tries(&self, tries: u32) -> bool {
        self.max_tries != 0 && tries >= self.max_tries
    }

    /// The goal the settings describe: the picked mutations and the typed ones together.
    pub fn from_settings(settings: &crate::settings::Settings) -> Goal {
        let mut mutations = settings.appraise_mutations.clone();
        for typed in settings.appraise_custom_mutations.split(',').map(str::trim).filter(|name| !name.is_empty()) {
            if !mutations.iter().any(|name| name.eq_ignore_ascii_case(typed)) {
                mutations.push(typed.to_string());
            }
        }
        Goal {
            mutations,
            stop_shiny: settings.appraise_stop_shiny,
            stop_sparkling: settings.appraise_stop_sparkling,
            min_weight_kg: settings.appraise_min_weight_kg,
            cap: settings.appraise_cap,
            max_tries: settings.appraise_max_tries,
        }
    }

    /// True when there is nothing to stop at, so a run would only spend C$.
    pub fn is_empty(&self) -> bool {
        self.mutations.is_empty() && !self.stop_shiny && !self.stop_sparkling && self.min_weight_kg <= 0.0
    }

    /// Why the fish is one the player wants, or None.
    pub fn hit(&self, fish: &HeldFish) -> Option<String> {
        if self.stop_shiny && fish.shiny == Some(true) {
            return Some("Shiny".into());
        }
        if self.stop_sparkling && fish.sparkling == Some(true) {
            return Some("Sparkling".into());
        }
        if self.min_weight_kg > 0.0
            && let Some(weight) = fish.weight_kg.filter(|weight| *weight >= self.min_weight_kg)
        {
            return Some(format!("{weight} kg"));
        }
        let mutation = match &fish.mutation {
            Some(mutation) if mutation.is_empty() => return None,
            Some(mutation) => mutation.clone(),
            None => mutation_of(&fish.name, &self.known_mutations())?,
        };
        self.mutations.iter().any(|wanted| wanted.eq_ignore_ascii_case(&mutation)).then_some(mutation)
    }

    /// The first rule that is on but cannot be checked on this fish, in the player's words.
    pub fn unreadable(&self, fish: &HeldFish) -> Option<&'static str> {
        if self.stop_shiny && fish.shiny.is_none() {
            return Some("Shiny cannot be read from the fish's info right now");
        }
        if self.stop_sparkling && fish.sparkling.is_none() {
            return Some("Sparkling cannot be read from the fish's info right now");
        }
        if self.min_weight_kg > 0.0 && fish.weight_kg.is_none() {
            return Some("the weight cannot be read from the fish's info right now");
        }
        None
    }

    /// The wiki's mutations and the wanted ones, so a typed mutation is found at the start of a name too.
    fn known_mutations(&self) -> Vec<String> {
        MUTATIONS.iter().map(|name| name.to_string()).chain(self.mutations.iter().cloned()).collect()
    }
}

/// The texts of the info billboard over the held fish (`Character.fishinfo`): `Info._Name`, `Info.Subvalues`
/// such as "Shiny Sparkling Albino", and `Weight` such as "11,988.9Kg". Its `Author` label holds a player's
/// name and is never read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FishInfo {
    pub name: String,
    pub subvalues: String,
    pub weight: String,
}

/// The held fish from its tool name and its info billboard. The billboard is trusted only when its name is
/// the tool's name, so a billboard left over from another fish is not read; then only the name is known.
pub fn held_fish(tool_name: &str, info: Option<&FishInfo>) -> HeldFish {
    let tool_name = tool_name.trim();
    let Some(info) = info.filter(|info| info.name.trim().eq_ignore_ascii_case(tool_name)) else {
        return HeldFish { name: tool_name.to_string(), ..HeldFish::default() };
    };
    let words: Vec<&str> = info.subvalues.split_whitespace().collect();
    let has = |wanted: &str| words.iter().any(|word| word.eq_ignore_ascii_case(wanted));
    let mutation = words.iter().filter(|word| !NAME_PREFIXES.iter().any(|prefix| prefix.eq_ignore_ascii_case(word))).copied().collect::<Vec<_>>().join(" ");
    HeldFish {
        name: tool_name.to_string(),
        mutation: Some(mutation),
        weight_kg: parse_weight_kg(&info.weight),
        shiny: Some(has("Shiny")),
        sparkling: Some(has("Sparkling")),
    }
}

/// A weight as the game writes it, in kg: "11,988.9Kg", "348.3kg", "1.2T" (tonnes).
pub fn parse_weight_kg(text: &str) -> Option<f32> {
    let text = text.trim().replace(',', "");
    let lower = text.to_lowercase();
    let (number, scale) = match lower.strip_suffix("kg") {
        Some(number) => (number.trim().to_string(), 1.0),
        None => (lower.strip_suffix('t')?.trim().to_string(), 1000.0),
    };
    number.parse::<f32>().ok().map(|value| value * scale).filter(|value| value.is_finite() && *value >= 0.0)
}

/// The mutation at the start of a fish's name, after any Shiny, Sparkling or size word: the longest known
/// mutation the name starts with, followed by a space. "Albino Trout" and "Shiny Big Albino Trout" have "Albino";
/// "Trout" and "Albinos Trout" have none.
pub fn mutation_of(name: &str, known: &[String]) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let skipped = words.iter().take_while(|word| NAME_PREFIXES.iter().any(|prefix| prefix.eq_ignore_ascii_case(word))).count();
    let name = words[skipped..].join(" ");
    let lower = name.to_lowercase();
    known
        .iter()
        .map(|mutation| mutation.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|mutation| !mutation.is_empty() && lower.strip_prefix(&mutation.to_lowercase()).is_some_and(|rest| rest.starts_with(' ')))
        .max_by_key(String::len)
        .map(|mutation| name.get(..mutation.len()).map_or_else(|| mutation.clone(), str::to_string))
}

/// A dialog row's text as the game stores it, `["Can you appraise this fish?"]`, as plain text. Text that is not
/// in that form is kept as it is, trimmed.
pub fn option_text(raw: &str) -> String {
    match serde_json::from_str::<Vec<String>>(raw.trim()) {
        Ok(parts) => parts.join(" ").trim().to_string(),
        Err(_) => raw.trim().to_string(),
    }
}

/// The price in "Sure! That'll cost 1,139 C$. Ready?": the number between "cost" and "C$".
pub fn parse_cost(speech: &str) -> Option<u64> {
    let lower = speech.to_lowercase();
    let after = &speech[lower.find("cost")? + "cost".len()..];
    let before_currency = &after[..after.find("C$")?];
    let digits: String = before_currency.trim().chars().filter(|c| *c != ',').collect();
    digits.parse().ok()
}

/// The price in "Can you appraise it again? [788 C$]". None for any other text.
fn again_cost(option: &str) -> Option<u64> {
    let price = option.strip_prefix(AGAIN_OPTION)?.trim().strip_prefix('[')?.strip_suffix(']')?;
    price.strip_suffix("C$")?.trim().replace(',', "").parse().ok()
}

/// Whether everything that was read of `before` is read of `fish` too.
fn is_loaded(fish: &HeldFish, before: &HeldFish) -> bool {
    (fish.weight_kg.is_some() || before.weight_kg.is_none())
        && (fish.mutation.is_some() || before.mutation.is_none())
        && (fish.shiny.is_some() || before.shiny.is_none())
        && (fish.sparkling.is_some() || before.sparkling.is_none())
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The fish is one the player wants. `why` is the mutation, "Shiny", "Sparkling" or the weight.
    Hit { fish: String, why: String, tries: u32, spent: u64 },
    /// The next appraisal would go over the C$ cap.
    Cap { fish: String, tries: u32, spent: u64, next_cost: u64 },
    MaxTries { fish: String, tries: u32, spent: u64 },
    /// The run stopped on something unexpected.
    Failed { reason: String, tries: u32, spent: u64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Running,
    Done(Outcome),
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    /// The prompt key went down; the dialog should open.
    Open { since: Instant },
    /// At the main menu: "Can you appraise this fish?" is clicked.
    Ask,
    /// The question went in; the NPC should name the price and offer Yes! and No.
    AwaitPrice { since: Instant, speech_before: Option<String> },
    /// The option that asks for another appraisal is clicked; its text names the price.
    AskAgain { since: Instant, cost: u64 },
    /// It went in: the NPC asks for a Yes!, or appraises at once.
    AwaitAgain { since: Instant, cost: u64 },
    /// The fish was read; the dialog should show its menu again by itself.
    Reopen { since: Instant },
    /// The price is fine: "Yes!" is clicked.
    Pay { cost: u64, price_line: String },
    /// "Yes!" went in; the dialog should move on.
    AwaitPaid { since: Instant, cost: u64, price_line: String },
    /// Paid; the fish is read once it differs from before the payment, or after 1.5 s at most.
    Settle { until: Instant },
    /// Reading the appraised fish.
    ReadFish { since: Instant },
}

/// A click under way: the cursor moves, rests, nudges by one pixel, then the button goes down and up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Hover { at: ScreenPoint, until: Instant, text: &'static str },
    Nudge { at: ScreenPoint, until: Instant, text: &'static str },
    Down { until: Instant },
    /// A click that only finishes a line being said; it takes no option.
    Skip { until: Instant },
}

pub struct Task {
    goal: Goal,
    step: Option<Step>,
    click: Option<Click>,
    /// The step's click or key was sent and is waited on.
    sent: bool,
    tries: u32,
    spent: u64,
    /// The held fish's name as last read.
    fish: String,
    /// What the last appraisal gave, for the status line.
    last: Option<String>,
    /// The fish as read before the last payment, so a stale read after "Yes!" is not taken for the result.
    before: Option<HeldFish>,
    /// The search for the result popup, for 3 s after each "Yes!".
    popup_watch: Option<PopupWatch>,
    /// Since when Roblox has not been in front; nothing is clicked meanwhile.
    away_since: Option<Instant>,
    /// How often the click under way aimed anew.
    aims: u32,
    /// The cursor was left on the "appraise it again" option by the last click on it.
    parked: bool,
    /// The menu was seen gone since the last click on "appraise it again".
    menu_gone: bool,
    /// Clicks on "appraise it again" in a row that did not go in.
    misses: u32,
    /// Clicks made to finish the line being said now.
    skips: u32,
    /// The dialog closes after each appraisal, so E is pressed without waiting for it.
    closes: bool,
}

/// An option's row on the screen: where to click it, and how far it reaches to both sides.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    aim: ScreenPoint,
    left: i32,
    right: i32,
}

impl Row {
    /// Whether `point` is on the row's middle line, away from its ends.
    fn holds(&self, point: ScreenPoint) -> bool {
        (point.y - self.aim.y).abs() <= MOVE_SLACK && point.x >= self.left + MOVE_SLACK && point.x <= self.right - MOVE_SLACK
    }
}

impl Task {
    pub fn new(goal: Goal) -> Self {
        Self { goal, step: None, click: None, sent: false, tries: 0, spent: 0, fish: String::new(), last: None, before: None, popup_watch: None, away_since: None, aims: 0, parked: false, menu_gone: false, misses: 0, skips: 0, closes: false }
    }

    /// The appraisals paid for so far.
    pub fn tries(&self) -> u32 {
        self.tries
    }

    /// The C$ spent so far.
    pub fn spent(&self) -> u64 {
        self.spent
    }

    /// What the last appraisal gave, such as "Albino Trout".
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let progress = match self.step(now, ports) {
            Ok(progress) => progress,
            Err(error) => self.fail(format!("Windows refused an input: {error}")),
        };
        if progress != Progress::Running {
            self.release(ports.input);
        }
        progress
    }

    /// Lets the button go if a click holds it down. Safe to call at any time, more than once.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if matches!(self.click.take(), Some(Click::Down { .. } | Click::Skip { .. })) {
            let _ = input.mouse_left_up();
        }
    }

    fn fail(&self, reason: impl Into<String>) -> Progress {
        let reason = reason.into();
        log::debug!("Auto appraise: failing in step {:?} after {} tries ({} C$): {reason}", self.step, self.tries, self.spent);
        Progress::Done(Outcome::Failed { reason, tries: self.tries, spent: self.spent })
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if let Some(click) = self.click {
            return self.press(now, click, ports);
        }
        if !ports.window.is_foreground() {
            let since = *self.away_since.get_or_insert_with(|| {
                log::info!("Auto appraise: waiting for Roblox to be in front (click into the game)");
                now
            });
            if now.saturating_duration_since(since) >= FRONT_WAIT {
                return Ok(self.fail("Roblox was not in front for 20 s"));
            }
            return Ok(Progress::Running);
        }
        self.away_since = None;
        self.watch_popup(now, ports);
        let Some(step) = self.step.clone() else {
            return Ok(self.begin(now, ports));
        };
        match step {
            Step::Open { since } => {
                if !ports.game.options().is_empty() {
                    return Ok(self.follow_dialog(now, ports));
                }
                if now.saturating_duration_since(since) >= OPEN_WAIT {
                    return Ok(self.fail("the Appraiser's dialog did not open"));
                }
            }
            Step::Ask => {
                if self.goal.out_of_tries(self.tries) {
                    return Ok(Progress::Done(Outcome::MaxTries { fish: self.fish.clone(), tries: self.tries, spent: self.spent }));
                }
                if !self.sent {
                    let speech_before = ports.game.speech();
                    let progress = self.click_option(now, ASK_OPTION, ports)?;
                    self.step = Some(Step::AwaitPrice { since: now, speech_before });
                    return Ok(progress);
                }
            }
            Step::Reopen { since } => {
                let open = !ports.game.options().is_empty();
                if !open && now.saturating_duration_since(since) < REOPEN_WAIT {
                    if now.saturating_duration_since(since) < SKIP_WITHIN {
                        self.skip_line(now, since, ports)?;
                    }
                    return Ok(Progress::Running);
                }
                if !open {
                    self.closes = true;
                }
                return Ok(self.follow_dialog(now, ports));
            }
            Step::AskAgain { since, cost } => {
                self.menu_gone = false;
                self.skips = 0;
                if self.parked && now.saturating_duration_since(since) < PARKED_WAIT {
                    let (Some(cursor), Some(row)) = (ports.window.cursor(), self.option_row(AGAIN_OPTION, ports)) else {
                        return Ok(Progress::Running);
                    };
                    if row.holds(cursor) {
                        // One pixel to and fro, so the game sees the cursor on the row that came up under it.
                        let at = ScreenPoint { x: if cursor.x > row.aim.x { cursor.x - 1 } else { cursor.x + 1 }, y: cursor.y };
                        ports.input.move_cursor(at)?;
                        self.click = Some(Click::Nudge { at, until: now + PARKED_HOVER, text: AGAIN_OPTION });
                        self.aims = 0;
                        self.step = Some(Step::AwaitAgain { since: now, cost });
                    }
                    return Ok(Progress::Running);
                }
                let progress = self.click_option(now, AGAIN_OPTION, ports)?;
                self.step = Some(Step::AwaitAgain { since: now, cost });
                return Ok(progress);
            }
            Step::AwaitAgain { since, cost } => {
                let progress = self.await_again(now, since, cost, ports);
                // The player's own line is being said: the menu is gone and stays gone until the new fish is there.
                if progress == Progress::Running && self.menu_gone && matches!(self.step, Some(Step::AwaitAgain { .. })) && now.saturating_duration_since(since) < SKIP_GAP * 4 {
                    self.skip_line(now, since + SKIP_GAP, ports)?;
                }
                return Ok(progress);
            }
            Step::AwaitPrice { since, speech_before } => return Ok(self.await_price(now, since, speech_before.as_deref(), ports)),
            Step::Pay { cost, price_line } => {
                let options = ports.game.options();
                let texts = texts(&options);
                if texts != [YES_OPTION, NO_OPTION] {
                    return Ok(self.fail(format!("the dialog no longer offers Yes! and No ({})", texts.join(" | "))));
                }
                // What is on screen before paying, so only texts the appraisal brings up are logged after it.
                let seen = ports.game.result_texts().into_iter().collect();
                self.popup_watch = Some(PopupWatch { until: now + POPUP_WATCH + HOVER * 2 + CLICK_HOLD, next_scan: now, seen });
                let progress = self.click_option(now, YES_OPTION, ports)?;
                self.step = Some(Step::AwaitPaid { since: now, cost, price_line });
                return Ok(progress);
            }
            Step::AwaitPaid { since, cost, price_line } => return Ok(self.await_paid(now, since, cost, &price_line, ports)),
            Step::Settle { until } => {
                let changed = self.new_fish(ports).is_some();
                let popup = ports.game.appraise_result_popup();
                if let Some(text) = &popup {
                    log::info!("Auto appraise: the result popup reads {text:?}");
                }
                if changed || popup.is_some() || now >= until {
                    self.go(Step::ReadFish { since: now });
                }
            }
            Step::ReadFish { since } => return Ok(self.read_fish(now, since, ports)),
        }
        Ok(Progress::Running)
    }

    /// The checks before the first appraisal: a readable fish in hand, rules that can be checked, the Appraiser
    /// near, and no wanted result yet.
    fn begin(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let fish = match ports.game.held_fish() {
            None => return self.fail("your hand cannot be read"),
            Some(None) => return self.fail("hold the fish you want appraised"),
            Some(Some(fish)) => fish,
        };
        log::info!("Auto appraise: the fish in hand is {:?} (weight {:?}, shiny {:?}, sparkling {:?})", fish.name, fish.weight_kg, fish.shiny, fish.sparkling);
        self.fish = fish.name.clone();
        self.before = Some(fish.clone());
        if self.goal.is_empty() {
            return self.fail("pick a mutation or a rule to stop at first");
        }
        if let Some(problem) = self.goal.unreadable(&fish) {
            return self.fail(problem);
        }
        if let Some(why) = self.goal.hit(&fish) {
            return Progress::Done(Outcome::Hit { fish: fish.name, why, tries: 0, spent: 0 });
        }
        match ports.game.appraiser_distance() {
            None => return self.fail("the Appraiser cannot be found: stand at the Appraiser in Moosewood"),
            Some(distance) if distance > NEAR_STUDS => {
                return self.fail(format!("walk up to the Appraiser first ({distance:.0} studs away)"));
            }
            Some(_) => {}
        }
        self.follow_dialog(now, ports)
    }

    /// Picks the next step from what the dialog shows now.
    fn follow_dialog(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let options = ports.game.options();
        let texts = texts(&options);
        if texts.is_empty() {
            // Closed: the prompt key opens it, only while the player stands in the prompt's reach.
            return match ports.game.appraiser_distance() {
                Some(distance) if distance <= PROMPT_REACH_STUDS => match ports.input.tap_key(PROMPT_KEY) {
                    Ok(()) => {
                        log::debug!("Auto appraise: pressing E to talk to the Appraiser ({distance:.1} studs)");
                        self.go(Step::Open { since: now });
                        Progress::Running
                    }
                    Err(error) => self.fail(format!("Windows refused an input: {error}")),
                },
                Some(distance) => self.fail(format!("too far from the Appraiser to talk ({distance:.0} studs)")),
                None => self.fail("the Appraiser cannot be found"),
            };
        }
        if texts == [YES_OPTION, NO_OPTION] {
            // A price was asked before the run started.
            let speech = ports.game.speech().unwrap_or_default();
            return match parse_cost(&speech) {
                Some(cost) => self.price(cost, speech),
                None => self.fail(format!("the dialog offers Yes! and No but the Appraiser said {speech:?}")),
            };
        }
        if texts.contains(&ASK_OPTION) {
            self.go(Step::Ask);
            return Progress::Running;
        }
        if let Some(cost) = texts.iter().find_map(|text| again_cost(text)) {
            if let Some(stop) = self.refuse_price(cost) {
                return stop;
            }
            self.go(Step::AskAgain { since: now, cost });
            return Progress::Running;
        }
        self.fail(format!("the dialog shows other options ({}): close it and try again", texts.join(" | ")))
    }

    /// Waits for the NPC to name the price after the question.
    fn await_price(&mut self, now: Instant, since: Instant, speech_before: Option<&str>, ports: &mut Ports) -> Progress {
        let speech = ports.game.speech().unwrap_or_default();
        if let Some(cost) = parse_cost(&speech) {
            if texts(&ports.game.options()) == [YES_OPTION, NO_OPTION] {
                return self.price(cost, speech);
            }
        } else if Some(speech.as_str()) != speech_before && !speech.is_empty() && !MENU_LINES.contains(&speech.as_str()) {
            log::warn!("Auto appraise: the Appraiser answered {speech:?}");
            return self.fail(format!("the Appraiser said {speech:?}"));
        }
        if now.saturating_duration_since(since) >= STEP_WAIT {
            return self.fail("the Appraiser did not name a price");
        }
        Progress::Running
    }

    /// Checks a named price against the cap, then goes on to pay it.
    fn price(&mut self, cost: u64, price_line: String) -> Progress {
        if let Some(stop) = self.refuse_price(cost) {
            return stop;
        }
        self.go(Step::Pay { cost, price_line });
        Progress::Running
    }

    /// How the run ends when `cost` may not be paid: too many tries or over the cap. None when it may.
    fn refuse_price(&self, cost: u64) -> Option<Progress> {
        log::info!("Auto appraise: the Appraiser asks {cost} C$ ({} spent of {} so far)", self.spent, self.goal.cap);
        if self.goal.out_of_tries(self.tries) {
            return Some(Progress::Done(Outcome::MaxTries { fish: self.fish.clone(), tries: self.tries, spent: self.spent }));
        }
        if cost == 0 || self.spent.saturating_add(cost) > self.goal.cap {
            return Some(Progress::Done(Outcome::Cap { fish: self.fish.clone(), tries: self.tries, spent: self.spent, next_cost: cost }));
        }
        None
    }

    /// The fish in hand when it is another than before the payment and everything that could be read of the old one
    /// can be read of it. The game fills a new item's weight and mutation in a moment after its name.
    fn new_fish(&self, ports: &mut Ports) -> Option<HeldFish> {
        let fish = ports.game.held_fish()??;
        let Some(before) = &self.before else { return Some(fish) };
        (fish != *before && is_loaded(&fish, before)).then_some(fish)
    }

    /// After "appraise it again": a Yes! and No is answered like the first one, a new fish means it is paid.
    fn await_again(&mut self, now: Instant, since: Instant, cost: u64, ports: &mut Ports) -> Progress {
        let speech = ports.game.speech().unwrap_or_default();
        if REFUSALS.contains(&speech.trim()) {
            log::warn!("Auto appraise: the Appraiser said {speech:?}");
            return self.fail(format!("the Appraiser said {speech:?}"));
        }
        if texts(&ports.game.options()) == [YES_OPTION, NO_OPTION] && let Some(cost) = parse_cost(&speech) {
            return self.price(cost, speech);
        }
        let changed = self.new_fish(ports).is_some();
        let shown = texts(&ports.game.options()).iter().any(|text| again_cost(text).is_some());
        self.menu_gone |= !shown;
        if !changed && !self.menu_gone && now.saturating_duration_since(since) >= MISSED_AFTER {
            log::debug!("Auto appraise: the click on {AGAIN_OPTION:?} did not go in, clicking it again");
            self.misses += 1;
            if self.misses >= MISSES {
                return self.fail(format!("the option {AGAIN_OPTION:?} does not take the click"));
            }
            self.parked = false;
            return self.follow_dialog(now, ports);
        }
        // The menu went away and is back: the appraisal is done, even when it gave the very same fish.
        let back = self.menu_gone && shown;
        if changed || back || now.saturating_duration_since(since) >= STEP_WAIT {
            // Without a sign of it the price is still counted, so the cap can never be passed.
            self.tries += 1;
            self.spent = self.spent.saturating_add(cost);
            self.misses = 0;
            self.parked = true;
            log::info!("Auto appraise: paid {cost} C$ for appraisal {} ({} C$ in all), new fish seen {changed}", self.tries, self.spent);
            if back && !changed {
                self.go(Step::ReadFish { since: now });
                return Progress::Running;
            }
            self.go(Step::Settle { until: now + SETTLE });
        }
        Progress::Running
    }

    /// Waits for the dialog to move on after "Yes!", then counts the C$.
    fn await_paid(&mut self, now: Instant, since: Instant, cost: u64, price_line: &str, ports: &mut Ports) -> Progress {
        let speech = ports.game.speech().unwrap_or_default();
        if REFUSALS.contains(&speech.trim()) {
            log::warn!("Auto appraise: after Yes! the Appraiser said {speech:?}");
            return self.fail(format!("the Appraiser said {speech:?}"));
        }
        let moved_on = texts(&ports.game.options()) != [YES_OPTION, NO_OPTION] || (!speech.is_empty() && speech != price_line);
        if moved_on {
            self.tries += 1;
            self.spent = self.spent.saturating_add(cost);
            log::info!("Auto appraise: paid {cost} C$ for appraisal {} ({} C$ in all); the Appraiser said {speech:?}", self.tries, self.spent);
            self.go(Step::Settle { until: now + SETTLE });
            return Progress::Running;
        }
        if now.saturating_duration_since(since) >= STEP_WAIT {
            // The click may have gone in without the dialog showing it: the price is counted, to be safe.
            self.spent = self.spent.saturating_add(cost);
            log::warn!("Auto appraise: the dialog did not move on after Yes!; {cost} C$ counted as spent to be safe");
            return self.fail(format!("the dialog did not move on after Yes! ({cost} C$ may have been paid)"));
        }
        Progress::Running
    }

    /// Reads the appraised fish and decides whether to go again.
    fn read_fish(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Progress {
        let fish = match ports.game.held_fish() {
            Some(Some(fish)) if self.before.as_ref().is_none_or(|before| is_loaded(&fish, before)) => fish,
            _ if now.saturating_duration_since(since) < FISH_WAIT => return Progress::Running,
            // Going on would pay over a result nobody has read.
            Some(Some(_)) => return self.fail("the appraised fish could not be read"),
            _ => return self.fail("the fish is no longer in your hand"),
        };
        log::info!("Auto appraise: appraisal {} gave {:?} (weight {:?}, shiny {:?}, sparkling {:?})", self.tries, fish.name, fish.weight_kg, fish.shiny, fish.sparkling);
        self.fish = fish.name.clone();
        self.last = Some(describe(&fish));
        self.before = Some(fish.clone());
        if let Some(why) = self.goal.hit(&fish) {
            return Progress::Done(Outcome::Hit { fish: fish.name, why, tries: self.tries, spent: self.spent });
        }
        if let Some(problem) = self.goal.unreadable(&fish) {
            return self.fail(problem);
        }
        if self.goal.out_of_tries(self.tries) {
            return Progress::Done(Outcome::MaxTries { fish: fish.name, tries: self.tries, spent: self.spent });
        }
        if !self.closes && ports.game.options().is_empty() {
            self.go(Step::Reopen { since: now });
            // A fish that took long to read leaves no time to skip before the menu comes up.
            self.skips = if now.saturating_duration_since(since) < SKIP_GAP { 0 } else { SKIPS };
            return Progress::Running;
        }
        self.follow_dialog(now, ports)
    }

    /// For 3 s after "Yes!", logs (debug) every new text that mentions a weight or a mutation.
    fn watch_popup(&mut self, now: Instant, ports: &mut Ports) {
        let Some(watch) = self.popup_watch.as_mut() else {
            return;
        };
        if now > watch.until {
            self.popup_watch = None;
            return;
        }
        if now < watch.next_scan {
            return;
        }
        watch.next_scan = now + POPUP_SCAN_GAP;
        for text in ports.game.result_texts() {
            if watch.seen.insert(text.clone()) {
                log::debug!("Auto appraise: new text after Yes!: {text}");
            }
        }
    }

    /// A click finishes the line being said, so the next thing comes sooner. Only for callers that know no menu can
    /// come up before the button is up again: it would take an option whose price nobody has read.
    fn skip_line(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Result<(), InputError> {
        let in_game = ports.window.is_foreground() && ports.window.cursor().is_some_and(|cursor| ports.window.shows_game_at(cursor));
        if in_game && self.skips < SKIPS && now.saturating_duration_since(since) >= SKIP_GAP * self.skips {
            self.skips += 1;
            ports.input.mouse_left_down()?;
            self.click = Some(Click::Skip { until: now + CLICK_HOLD });
        }
        Ok(())
    }

    fn go(&mut self, step: Step) {
        log::debug!("Auto appraise: step {:?} -> {step:?}", self.step);
        self.step = Some(step);
        self.sent = false;
    }

    /// Starts a click on the option whose text is exactly `text`. The run stops when there is no such option, or
    /// more than one, or its place on the screen is not known.
    fn click_option(&mut self, now: Instant, text: &'static str, ports: &mut Ports) -> Result<Progress, InputError> {
        let Some(at) = self.option_point(text, ports) else {
            return Ok(self.fail(format!("the option {text:?} is not on the screen")));
        };
        log::debug!("Auto appraise: clicking {text:?} at {at:?}");
        ports.input.glide_cursor(at)?;
        self.click = Some(Click::Hover { at, until: now + HOVER, text });
        self.aims = 0;
        self.sent = true;
        Ok(Progress::Running)
    }

    /// The screen point to click on the one option whose text is exactly `text`, worked out from memory now.
    fn option_point(&self, text: &str, ports: &mut Ports) -> Option<ScreenPoint> {
        self.option_row(text, ports).map(|row| row.aim)
    }

    fn option_row(&self, text: &str, ports: &mut Ports) -> Option<Row> {
        let options = ports.game.options();
        let mut matching = options.iter().filter(|option| option.text == text || (text == AGAIN_OPTION && again_cost(&option.text).is_some()));
        let option = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        let rect = option.rect?;
        let client = ports.window.client_rect()?;
        let viewport = ports.game.viewport()?;
        let x = rect.x + (rect.w * CLICK_INTO_ROW).min(CLICK_INTO_ROW_MAX_PX);
        let middle = rect.y + rect.h / 2.0;
        let aim = coords::gui_to_screen((x, middle), client, viewport)?;
        let left = coords::gui_to_screen((rect.x, middle), client, viewport)?.x;
        let right = coords::gui_to_screen((rect.x + rect.w, middle), client, viewport)?.x;
        (coords::contains(client, aim) && ports.window.shows_game_at(aim)).then_some(Row { aim, left, right })
    }

    fn press(&mut self, now: Instant, click: Click, ports: &mut Ports) -> Result<Progress, InputError> {
        self.click = match click {
            Click::Hover { at, until, text } if now >= until => {
                let nudged = ScreenPoint { x: at.x + 1, y: at.y };
                ports.input.move_cursor(nudged)?;
                Some(Click::Nudge { at: nudged, until: now + HOVER, text })
            }
            Click::Nudge { at, until, text } if now >= until => {
                // The option is looked up again: it must still be there with the same text, under the cursor. A row
                // that only grows to the side while its text is typed out stays under it.
                let row = self.option_row(text, ports);
                let again = row.map(|row| row.aim);
                let still_there = row.is_some_and(|row| row.holds(at));
                let on_target = ports.window.cursor().is_some_and(|cursor| (cursor.x - at.x).abs() <= CURSOR_SLACK && (cursor.y - at.y).abs() <= CURSOR_SLACK);
                log::debug!("Auto appraise: button down on {text:?} at {at:?}, option now at {again:?}, cursor on target {on_target}");
                if !still_there && self.aims < AIMS {
                    // The row is still sliding in or growing: rest on its new place.
                    self.aims += 1;
                    let at = again.unwrap_or(at);
                    ports.input.move_cursor(at)?;
                    self.click = Some(Click::Hover { at, until: now + AIM_AGAIN_HOVER, text });
                    return Ok(Progress::Running);
                }
                if !still_there {
                    self.click = None;
                    return Ok(self.fail(format!("the option {text:?} moved or changed before the click, so it was not made")));
                }
                if !ports.window.is_foreground() || !on_target {
                    self.click = None;
                    return Ok(self.fail("the mouse moved or Roblox left the front, so the click was not made"));
                }
                ports.input.mouse_left_down()?;
                Some(Click::Down { until: now + CLICK_HOLD })
            }
            Click::Down { until } if now >= until => {
                ports.input.mouse_left_up()?;
                // The answer is waited for from the click on, however long the aiming took.
                if let Some(Step::AwaitPrice { since, .. } | Step::AwaitPaid { since, .. } | Step::AwaitAgain { since, .. }) = self.step.as_mut() {
                    *since = now;
                }
                None
            }
            Click::Skip { until } if now >= until => {
                ports.input.mouse_left_up()?;
                None
            }
            waiting => Some(waiting),
        };
        Ok(Progress::Running)
    }
}

/// The fish in a few words for the status line: "Shiny Albino Scalloped Hammerhead, 11988.9 kg".
fn describe(fish: &HeldFish) -> String {
    let mut words: Vec<String> = Vec::new();
    if fish.shiny == Some(true) {
        words.push("Shiny".into());
    }
    if fish.sparkling == Some(true) {
        words.push("Sparkling".into());
    }
    words.extend(fish.mutation.clone().filter(|mutation| !mutation.is_empty()));
    words.push(fish.name.clone());
    let weight = fish.weight_kg.map(|kg| format!(", {kg} kg")).unwrap_or_default();
    format!("{}{weight}", words.join(" "))
}

fn texts(options: &[DialogOption]) -> Vec<&str> {
    options.iter().map(|option| option.text.as_str()).collect()
}

/// The note the window shows when a run ends. A failure starts with "Appraise failed: ", which carries bug
/// code E404.
pub fn outcome_note(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Hit { fish, why, tries: 0, .. } => format!("Appraisal done: the fish already has {why} ({fish}), nothing paid"),
        Outcome::Hit { fish, why, tries, spent } => format!("Appraisal done: {why} after {tries} tries, {spent} C$ ({fish})"),
        Outcome::Cap { fish, tries, spent, next_cost } => {
            format!("Appraisal stopped at the C$ cap: {tries} tries, {spent} C$, the next costs {next_cost} C$ ({fish})")
        }
        Outcome::MaxTries { fish, tries, spent } => format!("Appraisal stopped at your limit of {tries} tries, {spent} C$ ({fish})"),
        Outcome::Failed { reason, tries, spent } => format!("Appraise failed: {reason} ({tries} tries, {spent} C$)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::ClientRect;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TICK: Duration = Duration::from_millis(10);
    const PRICE: u64 = 139;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Menu {
        Closed,
        Main,
        Ready,
        /// Some other sub menu.
        Other,
    }

    /// A small Appraiser: a dialog with its menus and a fish whose name changes on each paid appraisal.
    struct World {
        menu: Menu,
        speech: String,
        fish: Option<String>,
        /// The next appraisals give these names in turn.
        rolls: Vec<&'static str>,
        distance: f32,
        clicks: Vec<String>,
        keys: u32,
        paid: u64,
        cursor: Option<ScreenPoint>,
        down: bool,
        foreground: bool,
        /// The Appraiser answers this instead of naming a price.
        reply: Option<&'static str>,
        /// The row texts of the main menu.
        main: Vec<&'static str>,
        weight: Option<f32>,
        /// After the first appraisal the menu offers the next one with its price; it asks for a Yes! or pays at once.
        again: Option<bool>,
        /// The rows sit this far left of their place at first and slide in over the reads.
        slide: std::cell::Cell<f32>,
        /// Reads of the new fish that lack its weight.
        loading: std::cell::Cell<u32>,
        /// After "appraise it again" the menu is gone for this many reads.
        gone_for: u32,
        gone: std::cell::Cell<u32>,
        /// Clicks on "appraise it again" that the game ignores.
        ignores: u32,
    }

    const AGAIN_ROW: &str = "Can you appraise it again? [788 C$]";

    impl World {
        fn new() -> Self {
            World {
                menu: Menu::Main,
                speech: MENU_LINES[0].into(),
                fish: Some("Trout".into()),
                rolls: vec!["Glossy Trout", "Albino Trout"],
                distance: 5.0,
                clicks: Vec::new(),
                keys: 0,
                paid: 0,
                cursor: None,
                down: false,
                foreground: true,
                reply: None,
                main: vec![ASK_OPTION, "How does 'appraising' work?", "Nevermind."],
                weight: None,
                again: None,
                slide: std::cell::Cell::new(0.0),
                loading: std::cell::Cell::new(0),
                gone_for: 0,
                gone: std::cell::Cell::new(0),
                ignores: 0,
            }
        }

        fn rows(&self) -> Vec<&'static str> {
            match self.menu {
                Menu::Closed => Vec::new(),
                Menu::Main => self.main.clone(),
                Menu::Ready => vec![YES_OPTION, NO_OPTION],
                Menu::Other => vec!["Tell me more", "Nevermind."],
            }
        }

        fn row_rect(index: usize) -> Rect {
            Rect { x: 100.0, y: 100.0 + index as f32 * 52.0, w: 400.0, h: 52.0 }
        }

        fn row_at(&self, point: ScreenPoint) -> Option<&'static str> {
            self.rows().into_iter().enumerate().find_map(|(index, text)| {
                let rect = World::row_rect(index);
                let inside = point.x as f32 >= rect.x && point.x as f32 <= rect.x + rect.w && point.y as f32 >= rect.y && point.y as f32 <= rect.y + rect.h;
                inside.then_some(text)
            })
        }
    }

    #[derive(Clone)]
    struct Shared(Rc<RefCell<World>>);

    impl AppraiseGame for Shared {
        fn held_fish(&mut self) -> Option<Option<HeldFish>> {
            let world = self.0.borrow();
            if world.loading.get() > 0 {
                world.loading.set(world.loading.get() - 1);
                return Some(Some(HeldFish { name: "Trout".into(), mutation: None, weight_kg: None, shiny: None, sparkling: None }));
            }
            Some(world.fish.clone().map(|name| HeldFish { name, mutation: None, weight_kg: world.weight, shiny: None, sparkling: None }))
        }
        fn appraiser_distance(&mut self) -> Option<f32> {
            Some(self.0.borrow().distance)
        }
        fn speech(&mut self) -> Option<String> {
            Some(self.0.borrow().speech.clone())
        }
        fn options(&mut self) -> Vec<DialogOption> {
            let world = self.0.borrow();
            if world.gone.get() > 0 {
                world.gone.set(world.gone.get() - 1);
                return Vec::new();
            }
            let slide = world.slide.get();
            world.slide.set((slide - 15.0).max(0.0));
            let rect = |index| Rect { x: World::row_rect(index).x - slide, ..World::row_rect(index) };
            world.rows().into_iter().enumerate().map(|(index, text)| DialogOption { text: text.into(), rect: Some(rect(index)) }).collect()
        }
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((1000.0, 1000.0))
        }
    }

    impl GameWindow for Shared {
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: 1000, h: 1000 })
        }
        fn is_foreground(&self) -> bool {
            self.0.borrow().foreground
        }
        fn cursor(&self) -> Option<ScreenPoint> {
            self.0.borrow().cursor
        }
    }

    impl InputSink for Shared {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            self.0.borrow_mut().down = true;
            Ok(())
        }
        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            if !std::mem::take(&mut world.down) {
                return Ok(());
            }
            if world.gone.get() > 0 {
                return Ok(());
            }
            let Some(row) = world.cursor.and_then(|at| world.row_at(at)) else { return Ok(()) };
            world.clicks.push(row.to_string());
            match (world.menu, row) {
                (Menu::Main, ASK_OPTION) => match world.reply {
                    Some(reply) => world.speech = reply.into(),
                    None => {
                        world.speech = format!("Sure! That'll cost {PRICE} C$. Ready?");
                        world.menu = Menu::Ready;
                    }
                },
                (Menu::Main, AGAIN_ROW) if world.again == Some(true) => {
                    world.speech = "Sure! That'll cost 788 C$. Ready?".into();
                    world.menu = Menu::Ready;
                }
                (Menu::Main, AGAIN_ROW) if world.ignores > 0 => world.ignores -= 1,
                (Menu::Main, AGAIN_ROW) => {
                    world.gone.set(world.gone_for);
                    world.paid += 788;
                    world.fish = Some(world.rolls.remove(0).into());
                }
                (Menu::Ready, YES_OPTION) => {
                    world.paid += if world.speech.contains("788") { 788 } else { PRICE };
                    if world.again.is_some() {
                        world.main = vec![AGAIN_ROW, "How does 'appraising' work?", "Nevermind."];
                    }
                    if world.weight.is_some() {
                        world.loading.set(80);
                    }
                    if !world.rolls.is_empty() {
                        world.fish = Some(world.rolls.remove(0).into());
                    }
                    world.speech = MENU_LINES[1].into();
                    world.menu = Menu::Main;
                }
                (Menu::Ready, NO_OPTION) => {
                    world.speech = MENU_LINES[1].into();
                    world.menu = Menu::Main;
                }
                _ => {}
            }
            Ok(())
        }
        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            self.0.borrow_mut().cursor = Some(to);
            Ok(())
        }
        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            if key == PROMPT_KEY {
                world.keys += 1;
                // The prompt only works within its reach.
                if world.distance <= PROMPT_REACH_STUDS && world.menu == Menu::Closed {
                    world.menu = Menu::Main;
                    world.speech = MENU_LINES[0].into();
                }
            }
            Ok(())
        }
    }

    fn goal(mutations: &[&str]) -> Goal {
        Goal { mutations: mutations.iter().map(|m| m.to_string()).collect(), stop_shiny: false, stop_sparkling: false, min_weight_kg: 0.0, cap: 10_000, max_tries: 20 }
    }

    fn run(world: World, goal: Goal, limit: Duration) -> (Progress, Rc<RefCell<World>>) {
        let shared = Shared(Rc::new(RefCell::new(world)));
        let (mut game, window, mut input) = (shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new(goal);
        let start = Instant::now();
        let mut now = start;
        while now.saturating_duration_since(start) < limit {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input };
            let progress = task.update(now, &mut ports);
            if progress != Progress::Running {
                return (progress, shared.0);
            }
            now += TICK;
        }
        (Progress::Running, shared.0)
    }

    #[test]
    fn it_appraises_until_a_wanted_mutation_and_counts_every_c() {
        let (progress, world) = run(World::new(), goal(&["albino"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Hit { fish: "Albino Trout".into(), why: "Albino".into(), tries: 2, spent: 2 * PRICE }));
        let world = world.borrow();
        assert_eq!(world.clicks, [ASK_OPTION, YES_OPTION, ASK_OPTION, YES_OPTION]);
        assert_eq!((world.paid, world.down, world.keys), (2 * PRICE, false, 0));
    }

    #[test]
    fn the_next_appraisal_goes_through_the_again_option_whether_or_not_it_asks_first() {
        for asks in [true, false] {
            let mut world = World::new();
            world.again = Some(asks);
            world.rolls = vec!["Glossy Trout", "Mosaic Trout", "Albino Trout"];
            let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(60));
            let spent = PRICE + 2 * 788;
            assert_eq!(progress, Progress::Done(Outcome::Hit { fish: "Albino Trout".into(), why: "Albino".into(), tries: 3, spent }), "asks {asks}");
            assert_eq!(world.borrow().paid, spent);
            let mut capped = World::new();
            capped.again = Some(asks);
            let (progress, capped) = run(capped, Goal { cap: 900, ..goal(&["Hexed"]) }, Duration::from_secs(60));
            assert!(matches!(progress, Progress::Done(Outcome::Cap { tries: 1, next_cost: 788, .. })), "{progress:?}");
            assert_eq!(capped.borrow().paid, PRICE, "the next one would pass the cap");
        }
        assert_eq!(again_cost("Can you appraise it again? [1,066 C$]"), Some(1066));
        assert_eq!(again_cost("Can you appraise it again?"), None);
    }

    #[test]
    fn an_option_that_still_slides_in_is_clicked_once_it_rests() {
        let mut world = World::new();
        world.slide.set(45.0);
        world.rolls = vec!["Albino Trout"];
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(60));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 1, .. })), "{progress:?}");
        assert_eq!(world.borrow().clicks, [ASK_OPTION, YES_OPTION]);
    }

    /// A run on `rolls` through the again option, whose menu goes away for 0.5 s each time.
    fn again_world(rolls: Vec<&'static str>) -> World {
        let mut world = World::new();
        world.again = Some(false);
        world.gone_for = 50;
        world.rolls = rolls;
        world
    }

    #[test]
    fn the_cursor_waits_on_the_again_option_so_each_appraisal_is_quick() {
        let mut rolls = ["Glossy Trout", "Mosaic Trout"].repeat(5);
        rolls.push("Albino Trout");
        // The first two clicks take about a second; ten more at under 0.8 s each, 0.5 s of it the game's own.
        let (progress, world) = run(again_world(rolls), goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 11, spent, .. }) if spent == PRICE + 10 * 788), "{progress:?}");
        assert_eq!((world.borrow().paid, world.borrow().keys), (PRICE + 10 * 788, 0), "the dialog comes back without E");
    }

    #[test]
    fn a_missed_click_on_again_is_made_again_and_never_counted_as_paid() {
        let mut world = again_world(vec!["Glossy Trout", "Mosaic Trout", "Albino Trout"]);
        world.ignores = 2;
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(30));
        let spent = PRICE + 2 * 788;
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 3, spent: counted, .. }) if counted == spent), "{progress:?}");
        assert_eq!(world.borrow().paid, spent);
        let mut dead = again_world(vec!["Glossy Trout"]);
        dead.ignores = 99;
        let (progress, dead) = run(dead, goal(&["Albino"]), Duration::from_secs(30));
        assert!(matches!(progress, Progress::Done(Outcome::Failed { tries: 1, spent: PRICE, .. })), "{progress:?}");
        assert_eq!(dead.borrow().paid, PRICE);
    }

    #[test]
    fn an_appraisal_that_gives_the_very_same_fish_is_still_counted_once() {
        let world = again_world(vec!["Glossy Trout", "Glossy Trout", "Albino Trout"]);
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(30));
        let spent = PRICE + 2 * 788;
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 3, spent: counted, .. }) if counted == spent), "{progress:?}");
        assert_eq!(world.borrow().paid, spent);
    }

    #[test]
    fn a_result_that_is_still_loading_is_not_rolled_over() {
        let mut world = World::new();
        world.weight = Some(5.0);
        world.rolls = vec!["Albino Trout", "Glossy Trout"];
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(60));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 1, .. })), "{progress:?}");
        assert_eq!(world.borrow().paid, PRICE);
    }

    #[test]
    fn a_typed_mutation_counts_too() {
        let mut world = World::new();
        world.rolls = vec!["Clowned Triggerfish"];
        world.fish = Some("Triggerfish".into());
        let (progress, _) = run(world, goal(&["Clowned"]), Duration::from_secs(60));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { ref why, tries: 1, .. }) if why == "Clowned"), "{progress:?}");
    }

    #[test]
    fn it_stops_before_paying_over_the_cap() {
        let goal = Goal { cap: PRICE + 10, ..goal(&["Albino"]) };
        let (progress, world) = run(World::new(), goal, Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Cap { fish: "Glossy Trout".into(), tries: 1, spent: PRICE, next_cost: PRICE }));
        let world = world.borrow();
        assert_eq!(world.paid, PRICE);
        assert_eq!(world.clicks.iter().filter(|click| *click == YES_OPTION).count(), 1, "the second price is never paid");
    }

    #[test]
    fn it_stops_after_the_most_tries() {
        let no_limit = Goal { max_tries: 0, cap: 5 * PRICE, ..goal(&["Hexed"]) };
        let mut world = World::new();
        world.rolls = ["Glossy Trout", "Mosaic Trout"].repeat(5);
        let (progress, world) = run(world, no_limit, Duration::from_secs(60));
        assert!(matches!(progress, Progress::Done(Outcome::Cap { tries: 5, .. })), "0 tries is no limit, the C$ cap still stops it: {progress:?}");
        assert_eq!(world.borrow().paid, 5 * PRICE);
        let goal = Goal { max_tries: 1, ..goal(&["Albino"]) };
        let (progress, world) = run(World::new(), goal, Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::MaxTries { fish: "Glossy Trout".into(), tries: 1, spent: PRICE }));
        assert_eq!(world.borrow().paid, PRICE);
    }

    #[test]
    fn an_unexpected_reply_stops_the_run_without_paying() {
        let mut world = World::new();
        world.reply = Some("I can only appraise fish.");
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(60));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, tries: 0, spent: 0 }) if reason.contains("I can only appraise fish.")), "{progress:?}");
        assert_eq!(world.borrow().paid, 0);
        assert_eq!(world.borrow().clicks, [ASK_OPTION]);
    }

    #[test]
    fn a_menu_without_the_exact_question_is_never_clicked() {
        let mut world = World::new();
        world.main = vec!["Can you appraise this fish", "Nevermind."];
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(progress, Progress::Done(Outcome::Failed { .. })), "{progress:?}");
        assert!(world.borrow().clicks.is_empty() && world.borrow().cursor.is_none());
        let mut other = World::new();
        other.menu = Menu::Other;
        let (progress, other) = run(other, goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(progress, Progress::Done(Outcome::Failed { .. })), "{progress:?}");
        assert!(other.borrow().clicks.is_empty());
    }

    #[test]
    fn a_closed_dialog_is_opened_with_the_prompt_key_only_when_near() {
        let mut world = World::new();
        world.menu = Menu::Closed;
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(60));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 2, .. })), "{progress:?}");
        assert_eq!(world.borrow().keys, 1);
        let mut far = World::new();
        far.menu = Menu::Closed;
        far.distance = 12.0;
        let (progress, far) = run(far, goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("too far")), "{progress:?}");
        assert_eq!(far.borrow().keys, 0, "no key from too far away");
        let mut away = World::new();
        away.distance = 40.0;
        let (progress, away) = run(away, goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("walk up")), "{progress:?}");
        assert!(away.borrow().clicks.is_empty());
    }

    #[test]
    fn a_fish_that_already_has_a_wanted_mutation_is_not_appraised() {
        let mut world = World::new();
        world.fish = Some("Albino Trout".into());
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(10));
        assert_eq!(progress, Progress::Done(Outcome::Hit { fish: "Albino Trout".into(), why: "Albino".into(), tries: 0, spent: 0 }));
        assert!(world.borrow().clicks.is_empty());
    }

    #[test]
    fn a_rule_that_cannot_be_read_and_an_empty_hand_stop_before_any_click() {
        let weight = Goal { min_weight_kg: 50.0, ..goal(&[]) };
        let (progress, world) = run(World::new(), weight, Duration::from_secs(10));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("weight cannot be read")), "{progress:?}");
        assert!(world.borrow().clicks.is_empty());
        let mut empty = World::new();
        empty.fish = None;
        let (progress, _) = run(empty, goal(&["Albino"]), Duration::from_secs(10));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("hold the fish")), "{progress:?}");
        let (progress, _) = run(World::new(), goal(&[]), Duration::from_secs(10));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("pick a mutation")), "{progress:?}");
    }

    #[test]
    fn a_readable_weight_stops_the_run() {
        let mut world = World::new();
        world.weight = Some(80.0);
        let (progress, _) = run(world, Goal { min_weight_kg: 50.0, ..goal(&[]) }, Duration::from_secs(10));
        assert!(matches!(progress, Progress::Done(Outcome::Hit { tries: 0, .. })), "{progress:?}");
    }

    #[test]
    fn nothing_is_clicked_when_roblox_is_not_in_front() {
        let mut world = World::new();
        world.foreground = false;
        let mut early = World::new();
        early.foreground = false;
        let (progress, waiting) = run(early, goal(&["Albino"]), Duration::from_secs(10));
        assert_eq!(progress, Progress::Running, "it waits for Roblox to come to the front");
        assert!(waiting.borrow().clicks.is_empty());
        let (progress, world) = run(world, goal(&["Albino"]), Duration::from_secs(30));
        assert!(matches!(&progress, Progress::Done(Outcome::Failed { reason, .. }) if reason.contains("not in front")), "{progress:?}");
        assert!(world.borrow().clicks.is_empty());
    }

    #[test]
    fn names_prices_and_rows_are_read_as_the_game_writes_them() {
        let known: Vec<String> = MUTATIONS.iter().map(|m| m.to_string()).collect();
        assert_eq!(mutation_of("Albino Trout", &known), Some("Albino".into()));
        assert_eq!(mutation_of("albino  trout", &known), Some("albino".into()));
        assert_eq!(mutation_of("Albinos Trout", &known), None);
        assert_eq!(mutation_of("Trout", &known), None);
        assert_eq!(mutation_of("Shiny Sparkling Albino Scalloped Hammerhead", &known), Some("Albino".into()));
        assert_eq!(mutation_of("Shiny Giant Trout", &known), None);
        assert_eq!(parse_cost("Sure! That'll cost 139 C$. Ready?"), Some(139));
        assert_eq!(parse_cost("Sure! That'll cost 1,250 C$. Ready?"), Some(1250));
        assert_eq!(parse_cost("Welcome! How can I help you?"), None);
        assert_eq!(option_text("[\"Can you appraise this fish?\"]"), ASK_OPTION);
        assert_eq!(option_text(" Yes! "), YES_OPTION);
        assert!(outcome_note(&Outcome::Failed { reason: "x".into(), tries: 1, spent: 5 }).starts_with("Appraise failed: "));
        assert!(!outcome_note(&Outcome::MaxTries { fish: "Trout".into(), tries: 1, spent: 5 }).starts_with("Appraise failed"));
    }

    #[test]
    fn weights_are_read_in_kg_and_tonnes() {
        assert_eq!(parse_weight_kg("11,988.9Kg"), Some(11_988.9));
        assert_eq!(parse_weight_kg("348.3kg"), Some(348.3));
        assert_eq!(parse_weight_kg("1.2T"), Some(1200.0));
        assert_eq!(parse_weight_kg("11.99T"), Some(11_990.0));
        assert_eq!(parse_weight_kg("heavy"), None);
        assert_eq!(parse_weight_kg(""), None);
    }

    #[test]
    fn the_info_billboard_gives_shiny_sparkling_mutation_and_weight_only_for_the_fish_in_hand() {
        let info = |subvalues: &str| FishInfo { name: "Scalloped Hammerhead".into(), subvalues: subvalues.into(), weight: "11,988.9Kg".into() };
        let full = held_fish("Scalloped Hammerhead", Some(&info("Shiny Sparkling Albino")));
        assert_eq!((full.shiny, full.sparkling, full.mutation.as_deref(), full.weight_kg), (Some(true), Some(true), Some("Albino"), Some(11_988.9)));
        let sized = held_fish("Scalloped Hammerhead", Some(&info("Shiny Giant Rainbow Cluster")));
        assert_eq!((sized.shiny, sized.sparkling, sized.mutation.as_deref()), (Some(true), Some(false), Some("Rainbow Cluster")));
        let plain = held_fish("Scalloped Hammerhead", Some(&info("")));
        assert_eq!((plain.shiny, plain.sparkling, plain.mutation.as_deref()), (Some(false), Some(false), Some("")));
        let big = held_fish("Scalloped Hammerhead", Some(&info("Big")));
        assert_eq!(big.mutation.as_deref(), Some(""));
        let other = held_fish("Trout", Some(&info("Shiny Albino")));
        assert_eq!(other, HeldFish { name: "Trout".into(), ..HeldFish::default() }, "another fish's billboard is not read");
        let goal = Goal { stop_shiny: true, ..goal(&["Rainbow Cluster"]) };
        assert_eq!(goal.hit(&sized), Some("Shiny".into()));
        assert_eq!(Goal { stop_shiny: false, ..goal.clone() }.hit(&sized), Some("Rainbow Cluster".into()));
        assert_eq!(goal.hit(&plain), None, "a plain fish has no mutation, whatever its name");
        assert!(goal.unreadable(&plain).is_none() && goal.unreadable(&other).is_some());
    }

    #[test]
    fn the_goal_joins_picked_and_typed_mutations() {
        let settings = crate::settings::Settings {
            appraise_mutations: vec!["Albino".into()],
            appraise_custom_mutations: " Clowned, albino ,".into(),
            ..crate::settings::Settings::default()
        };
        let goal = Goal::from_settings(&settings);
        assert_eq!(goal.mutations, ["Albino", "Clowned"]);
        assert!(!goal.is_empty() && Goal::from_settings(&crate::settings::Settings::default()).is_empty());
    }
}
