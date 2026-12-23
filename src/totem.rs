// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto Totem: uses a totem from the hotbar between two catches, and uses it again once its effect is gone.
//!
//! The run is short and only presses keys the player presses: the totem's hotbar number, one click in the
//! middle of the game to use it, then the rod's slot (1). It never walks and never opens a window.
//!
//! What a totem does is learnt, not listed: the world read just before a use is compared with the reads in
//! the minute after it. The first part of the world that changed (the weather, the time, the event) is the
//! totem's effect, and the totem is used again when that part changes away from it. A totem whose effect is
//! never seen is used again after a fixed gap.

use std::time::{Duration, Instant};

use crate::coords::{self, ScreenPoint};
use crate::input::{InputError, InputSink, Key};
use crate::invsearch::{self, Search, SearchGame};
use crate::instance::Rect;
use crate::window::GameWindow;
use crate::settings::{TimeOfDay, TotemRule};
use crate::world::{NOTHING, WorldState};

/// How long a hotbar key may take to put the totem in the hand before it is pressed again.
const EQUIP_WAIT: Duration = Duration::from_millis(1200);
/// How often the hotbar key is pressed before the run gives up.
const EQUIP_TRIES: u32 = 3;
/// How long the totem rests in the hand before the use click, so the game has it ready.
const USE_SETTLE: Duration = Duration::from_millis(300);
/// How long the use click keeps the button down.
const CLICK_HOLD: Duration = Duration::from_millis(60);
/// How long the totem's spin takes after the click, before the rod is taken back.
const SPIN_WAIT: Duration = Duration::from_millis(3500);
/// How long the rod key may take to put the rod back in the hand before it is pressed again.
const ROD_WAIT: Duration = Duration::from_millis(500);
const ROD_TRIES: u32 = 3;
/// The key that holds the rod, as the fishing loop uses it.
const ROD_KEY: Key = Key::Digit1;
/// How long a whole run may take: the chore's expected time, with room for a search in the inventory.
pub const RUN_CAP: Duration = Duration::from_secs(20);
/// How long the inventory may take to open or close after G before G is pressed again.
const WINDOW_WAIT: Duration = Duration::from_millis(1200);
const WINDOW_TRIES: u32 = 3;
/// How long the cursor rests on a button before it is clicked.
const HOVER: Duration = Duration::from_millis(230);

/// How long after a use the world is watched for the totem's effect. Read live 2026-12-21: a Sundial turned
/// the time 54 s after its use, and the change must still hold for `EFFECT_HOLD`.
const EFFECT_WATCH: Duration = Duration::from_secs(120);
/// The least time between two uses: the Sundial Totem's cooldown is one minute.
const MIN_GAP: Duration = Duration::from_secs(90);
/// A change after a use must hold this long to count as the totem's effect, so a stray read is not taken.
const EFFECT_HOLD: Duration = Duration::from_secs(10);
/// After a run that could not use the totem, the next try waits this long.
const FAILED_GAP: Duration = Duration::from_secs(120);

/// The game as a totem run sees it.
pub trait TotemGame: SearchGame {
    /// The name of the tool in the character's hand, "" for an empty hand, None when it cannot be read.
    fn held_tool(&mut self) -> Option<String>;
    /// The hotbar's slots as (left edge, item text), None without a hotbar.
    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>>;
    /// The inventory window (G) shows.
    fn inventory_open(&mut self) -> bool;
    /// The inventory tile of the item `name`, when it shows in the window.
    fn inventory_tile(&mut self, name: &str) -> Option<Rect>;
    /// The game's viewport size, to turn GUI pixels into screen points.
    fn viewport(&mut self) -> Option<(f32, f32)>;
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn TotemGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Running,
    /// The use click went in and the rod was taken back.
    Used,
    /// The totem could not be used; fishing goes on.
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Equip { sent_at: Option<Instant>, tries: u32 },
    /// The totem is not on the hotbar: the inventory opens.
    OpenInventory { sent_at: Option<Instant>, tries: u32 },
    /// The totem's name goes into the inventory's search box (`search` drives it).
    Search,
    /// The search box is emptied again before the inventory closes.
    ClearSearch,
    /// The totem's tile is clicked until the totem is in the hand.
    Tile { sent_at: Option<Instant>, tries: u32 },
    /// The inventory closes with its X button: the cursor rests on it until `until`, then it is clicked. A run
    /// that is giving up closes it the same way.
    CloseAim { until: Option<Instant>, tries: u32 },
    CloseInventory { sent_at: Instant, tries: u32 },
    Use { held_since: Instant },
    Spin { since: Instant },
    Rod { sent_at: Option<Instant>, tries: u32 },
}

/// One use of the totem named `totem`.
pub struct Task {
    totem: String,
    stage: Stage,
    /// The button is down until then; it goes up on the next step at or after it.
    down_until: Option<Instant>,
    /// The use click went in: the totem is spent, whatever happens after.
    clicked: bool,
    /// This run opened the inventory.
    opened_inventory: bool,
    /// Why the run gives up, once the inventory it opened is closed.
    leaving: Option<String>,
    /// The search box's machine while the run uses it.
    search: Option<Search>,
}

impl Task {
    pub fn new(totem: &str) -> Self {
        Self { totem: totem.trim().to_string(), stage: Stage::Equip { sent_at: None, tries: 0 }, down_until: None, clicked: false, opened_inventory: false, leaving: None, search: None }
    }

    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let progress = match self.step(now, ports) {
            Ok(Progress::Running) => return Progress::Running,
            Ok(done) => done,
            Err(error) => Progress::Failed(format!("Windows refused a totem input: {error}")),
        };
        self.release(ports.input);
        // A run that ends some other way with the inventory it opened still up clicks its X, so fishing does not
        // click into it.
        if self.opened_inventory && ports.window.is_foreground() && ports.game.inventory_open()
            && let Some(at) = ports.game.close_button().and_then(|rect| centre(rect, ports))
        {
            let _ = ports.input.move_cursor(at);
            if ports.input.mouse_left_down().is_ok() {
                let _ = ports.input.mouse_left_up();
            }
        }
        self.settle(progress)
    }

    /// What a run that ends now comes to: once the click went in, the totem is spent and counts as used.
    pub fn settle(&self, progress: Progress) -> Progress {
        match progress {
            Progress::Failed(reason) if self.clicked => {
                log::info!("Auto totem: the run ended early ({reason}), but the totem was already used");
                Progress::Used
            }
            other => other,
        }
    }

    /// Lets the button go if this run holds it down. Safe to call at any time, more than once.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if self.down_until.take().is_some() {
            let _ = input.mouse_left_up();
        }
    }

    /// Gives up on the inventory search: the inventory is closed first, then the run ends with `reason`.
    fn leave(&mut self, reason: String, game: &mut dyn TotemGame) -> Progress {
        self.leaving = Some(reason);
        self.close(game);
        Progress::Running
    }

    /// Closes the inventory with its X, after the search box is emptied when it holds text.
    fn close(&mut self, game: &mut dyn TotemGame) {
        if game.search_text().is_some_and(|text| !text.is_empty()) {
            self.search = Some(Search::clear());
            self.stage = Stage::ClearSearch;
        } else {
            self.stage = Stage::CloseAim { until: None, tries: 0 };
        }
    }

    /// Does what the search box's machine asks. Returns its result once it has one.
    fn drive_search(&mut self, now: Instant, ports: &mut Ports) -> Result<Option<invsearch::Action>, InputError> {
        let Some(search) = self.search.as_mut() else {
            return Ok(Some(invsearch::Action::Failed("no search is running".into())));
        };
        match search.step(now, &mut *ports.game) {
            invsearch::Action::Wait => {}
            invsearch::Action::Click(_, point) => {
                let Some(at) = gui_point(point, ports) else {
                    return Ok(Some(invsearch::Action::Failed("the search box is outside the game window".into())));
                };
                self.click(now, at, ports.input)?;
            }
            invsearch::Action::Key(key) => ports.input.tap_key(key)?,
            invsearch::Action::SelectAll => ports.input.select_all()?,
            invsearch::Action::Type(text) => ports.input.type_text(&text)?,
            done => {
                self.search = None;
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// The inventory closed: the totem is used, or the run gives up.
    fn closed(&mut self, now: Instant) -> Progress {
        match self.leaving.take() {
            Some(reason) => Progress::Failed(reason),
            None => {
                self.stage = Stage::Use { held_since: now };
                Progress::Running
            }
        }
    }

    /// A short click at `at`: the button goes up on a later step.
    fn click(&mut self, now: Instant, at: ScreenPoint, input: &mut dyn InputSink) -> Result<(), InputError> {
        input.glide_cursor(ScreenPoint { x: at.x + 1, y: at.y })?;
        input.move_cursor(at)?;
        input.mouse_left_down()?;
        self.down_until = Some(now + CLICK_HOLD);
        Ok(())
    }

    /// The totem is in the hand and the next step is the use click.
    #[cfg(feature = "dev-tools")]
    pub fn ready_to_use(&self) -> bool {
        matches!(self.stage, Stage::Use { .. })
    }

    fn holds_totem(&self, held: Option<&str>) -> bool {
        held.is_some_and(|name| same_item(name, &self.totem))
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if let Some(until) = self.down_until {
            if now < until {
                return Ok(Progress::Running);
            }
            self.down_until = None;
            ports.input.mouse_left_up()?;
        }
        if !ports.window.is_foreground() {
            return Ok(Progress::Failed("Roblox is not in front".into()));
        }
        let held = ports.game.held_tool();
        match self.stage {
            Stage::Equip { sent_at, tries } => {
                if self.holds_totem(held.as_deref()) {
                    self.stage = Stage::Use { held_since: now };
                    return Ok(Progress::Running);
                }
                if sent_at.is_some_and(|at| now.saturating_duration_since(at) < EQUIP_WAIT) {
                    return Ok(Progress::Running);
                }
                if tries >= EQUIP_TRIES {
                    return Ok(Progress::Failed(format!("the {} would not come to hand", self.totem)));
                }
                let slots = ports.game.hotbar().unwrap_or_default();
                let slot = slot_of(&slots, &self.totem);
                if slot == Some(1) {
                    return Ok(Progress::Failed(format!("the {} is in slot 1, where the rod goes: move it to another slot", self.totem)));
                }
                let Some(key) = slot.and_then(Key::digit) else {
                    // Not on the hotbar: it is looked for in the inventory.
                    self.stage = Stage::OpenInventory { sent_at: None, tries: 0 };
                    return Ok(Progress::Running);
                };
                ports.input.tap_key(key)?;
                self.stage = Stage::Equip { sent_at: Some(now), tries: tries + 1 };
            }
            Stage::OpenInventory { sent_at, tries } => {
                if ports.game.inventory_open() {
                    self.search = Some(Search::new(&self.totem));
                    self.stage = Stage::Search;
                    return Ok(Progress::Running);
                }
                if sent_at.is_some_and(|at| now.saturating_duration_since(at) < WINDOW_WAIT) {
                    return Ok(Progress::Running);
                }
                if tries >= WINDOW_TRIES {
                    return Ok(Progress::Failed("the inventory would not open".into()));
                }
                ports.input.tap_key(Key::G)?;
                self.opened_inventory = true;
                self.stage = Stage::OpenInventory { sent_at: Some(now), tries: tries + 1 };
            }
            Stage::Search => match self.drive_search(now, ports)? {
                None => {}
                Some(invsearch::Action::Found(shown)) => {
                    if !shown.iter().any(|item| same_item(item, &self.totem)) {
                        return Ok(self.leave(format!("no {} in the inventory", self.totem), ports.game));
                    }
                    self.stage = Stage::Tile { sent_at: None, tries: 0 };
                }
                Some(invsearch::Action::Failed(reason)) => return Ok(self.leave(format!("inventory search: {reason}"), ports.game)),
                Some(other) => return Ok(self.leave(format!("inventory search ended with {other:?}"), ports.game)),
            },
            Stage::ClearSearch => {
                if let Some(done) = self.drive_search(now, ports)? {
                    if let invsearch::Action::Failed(reason) = done {
                        log::info!("Auto totem: the search box was not emptied: {reason}");
                    }
                    self.stage = Stage::CloseAim { until: None, tries: 0 };
                }
            }
            Stage::Tile { sent_at, tries } => {
                if self.holds_totem(held.as_deref()) {
                    self.close(ports.game);
                    return Ok(Progress::Running);
                }
                if sent_at.is_some_and(|at| now.saturating_duration_since(at) < EQUIP_WAIT) {
                    return Ok(Progress::Running);
                }
                if tries >= EQUIP_TRIES {
                    return Ok(self.leave(format!("the {} would not come to hand from the inventory", self.totem), ports.game));
                }
                let Some(at) = ports.game.inventory_tile(&self.totem).and_then(|rect| centre(rect, ports)) else {
                    return Ok(self.leave(format!("no {} in the inventory", self.totem), ports.game));
                };
                self.click(now, at, ports.input)?;
                self.stage = Stage::Tile { sent_at: Some(now), tries: tries + 1 };
            }
            Stage::CloseAim { until, tries } => {
                if !ports.game.inventory_open() {
                    return Ok(self.closed(now));
                }
                let Some(at) = ports.game.close_button().and_then(|rect| centre(rect, ports)) else {
                    return Ok(Progress::Failed(self.leaving.take().unwrap_or_else(|| "the inventory's X is not on screen".into())));
                };
                match until {
                    // The cursor rests on the X first, so the game sees it there before the click.
                    None => {
                        ports.input.glide_cursor(at)?;
                        self.stage = Stage::CloseAim { until: Some(now + HOVER), tries };
                    }
                    Some(until) if now >= until => {
                        self.click(now, at, ports.input)?;
                        self.stage = Stage::CloseInventory { sent_at: now, tries: tries + 1 };
                    }
                    Some(_) => {}
                }
            }
            Stage::CloseInventory { sent_at, tries } => {
                if !ports.game.inventory_open() {
                    return Ok(self.closed(now));
                }
                if now.saturating_duration_since(sent_at) < WINDOW_WAIT {
                    return Ok(Progress::Running);
                }
                if tries >= WINDOW_TRIES {
                    return Ok(Progress::Failed(self.leaving.take().unwrap_or_else(|| "the inventory would not close".into())));
                }
                self.stage = Stage::CloseAim { until: None, tries };
            }
            Stage::Use { held_since } => {
                if !self.holds_totem(held.as_deref()) {
                    return Ok(Progress::Failed(format!("the {} left the hand before its use", self.totem)));
                }
                if now.saturating_duration_since(held_since) < USE_SETTLE {
                    return Ok(Progress::Running);
                }
                let Some(client) = ports.window.client_rect() else {
                    return Ok(Progress::Failed("the game window cannot be read".into()));
                };
                let centre = coords::client_centre(client);
                if !ports.window.shows_game_at(centre) {
                    return Ok(Progress::Failed("another window covers the game".into()));
                }
                ports.input.glide_cursor(ScreenPoint { x: centre.x + 1, y: centre.y + 1 })?;
                ports.input.move_cursor(centre)?;
                ports.input.mouse_left_down()?;
                self.down_until = Some(now + CLICK_HOLD);
                self.clicked = true;
                self.stage = Stage::Spin { since: now };
            }
            Stage::Spin { since } => {
                if now.saturating_duration_since(since) >= SPIN_WAIT {
                    self.stage = Stage::Rod { sent_at: None, tries: 0 };
                }
            }
            Stage::Rod { sent_at, tries } => {
                let rod_back = held.as_deref().is_some_and(|name| !name.is_empty() && !same_item(name, &self.totem));
                if rod_back || tries >= ROD_TRIES {
                    // A rod that would not come back is taken by the fishing loop's own rod key.
                    return Ok(Progress::Used);
                }
                if sent_at.is_some_and(|at| now.saturating_duration_since(at) < ROD_WAIT) {
                    return Ok(Progress::Running);
                }
                ports.input.tap_key(ROD_KEY)?;
                self.stage = Stage::Rod { sent_at: Some(now), tries: tries + 1 };
            }
        }
        Ok(Progress::Running)
    }
}

fn centre(rect: Rect, ports: &mut Ports) -> Option<ScreenPoint> {
    gui_point((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), ports)
}

fn gui_point(point: (f32, f32), ports: &mut Ports) -> Option<ScreenPoint> {
    let client = ports.window.client_rect()?;
    let viewport = ports.game.viewport()?;
    coords::gui_to_screen(point, client, viewport).filter(|&at| coords::contains(client, at))
}

/// Whether two item names are the same item, ignoring case and spaces at the ends.
fn same_item(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// The hotbar slot, counted from 1 at the left, whose item is `name`. Slots go in order of their left edge; a
/// slot with no readable place goes last.
pub fn slot_of(slots: &[(Option<f32>, String)], name: &str) -> Option<usize> {
    let mut order: Vec<&(Option<f32>, String)> = slots.iter().collect();
    order.sort_by(|a, b| a.0.unwrap_or(f32::INFINITY).total_cmp(&b.0.unwrap_or(f32::INFINITY)));
    order.iter().position(|(_, text)| same_item(text, name)).map(|index| index + 1)
}

/// A part of the world that a totem can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Weather,
    Cycle,
    Event,
}

impl Part {
    const ALL: [Part; 3] = [Part::Event, Part::Weather, Part::Cycle];

    fn read(self, world: &WorldState) -> &str {
        match self {
            Part::Weather => &world.weather,
            Part::Cycle => &world.cycle,
            Part::Event => &world.event,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Part::Weather => "weather",
            Part::Cycle => "time",
            Part::Event => "event",
        }
    }
}

/// Whether the world allows `rule`'s totem now. A condition on a part of the world that is not read yet holds the
/// totem back, except for events, which only hold it back when one is seen.
pub fn allows(rule: &TotemRule, world: Option<&WorldState>) -> bool {
    let wants_time = rule.time != TimeOfDay::Any;
    let wants_weather = !rule.not_weather.trim().is_empty();
    if !wants_time && !wants_weather && !rule.skip_events {
        return true;
    }
    let Some(world) = world else {
        return false;
    };
    let time_ok = match rule.time {
        TimeOfDay::Any => true,
        TimeOfDay::Day => world.cycle.eq_ignore_ascii_case("Day"),
        TimeOfDay::Night => world.cycle.eq_ignore_ascii_case("Night"),
    };
    let weather_ok = !wants_weather || (!world.weather.is_empty() && !world.weather.eq_ignore_ascii_case(rule.not_weather.trim()));
    let event_on = |text: &str| !text.is_empty() && text != NOTHING;
    let events_ok = !rule.skip_events || !(event_on(&world.event) || event_on(&world.admin_event));
    time_ok && weather_ok && events_ok
}

/// When the totem is due: learns its effect after a use and asks for it again when that effect is gone.
#[derive(Debug, Default)]
pub struct Keeper {
    last_use: Option<Instant>,
    /// The world just before the last use, while its effect is still being looked for.
    before: Option<WorldState>,
    /// The part the totem changes and the value it gives it.
    effect: Option<(Part, String)>,
    /// A change seen after the last use, and since when: it becomes the effect once it has held.
    candidate: Option<(Part, String, Instant)>,
    /// The next try after a run that failed.
    retry_at: Option<Instant>,
    /// The totem was changed: the next use waits only for the cooldown.
    changed: bool,
    /// The part the totem's name says it changes (a Sundial the time): other changes are not taken for it.
    only: Option<Part>,
    /// The boss of a hunt totem, as its zone names it. Its totem waits while that hunt is up.
    hunt: Option<&'static str>,
    /// The hunt was seen up since the last use.
    hunt_seen: bool,
}

/// The boss a hunt totem calls, as the hunt's zone names it (read live: "Kraken Pool", "Megalodon Default").
fn named_hunt(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    if !name.contains("hunt") {
        return None;
    }
    ["megalodon", "kraken", "scylla", "dragon"].into_iter().find(|boss| name.contains(boss))
}

/// Whether the hunt for `boss` is up. None while the zones are not read.
fn hunt_up(boss: &str, world: Option<&WorldState>) -> Option<bool> {
    world?.spawns.as_ref().map(|zones| zones.iter().any(|zone| zone.to_lowercase().contains(boss)))
}

/// The part a totem changes when its name says so, so a weather change that happens to come first is not
/// taken for a Sundial's effect.
fn named_part(name: &str) -> Option<Part> {
    name.to_lowercase().contains("sundial").then_some(Part::Cycle)
}

impl Keeper {
    /// Tells the keeper the totem's name, for a totem whose name says what it changes.
    pub fn name(&mut self, name: &str) {
        self.only = named_part(name);
        self.hunt = named_hunt(name);
    }

    /// Notes whether this totem's hunt is up. True while it is, or while that is not known: a totem used then
    /// would be wasted.
    pub fn hunt_blocks(&mut self, world: Option<&WorldState>) -> bool {
        let Some(boss) = self.hunt else { return false };
        let up = hunt_up(boss, world);
        self.hunt_seen |= up == Some(true);
        up != Some(false)
    }

    /// Forgets what the totem does, as when the totem changes. The last use is kept, so the cooldown holds.
    pub fn reset(&mut self) {
        *self = Self { last_use: self.last_use, changed: true, only: self.only, hunt: self.hunt, ..Self::default() };
    }

    /// Whether a run is due now. `world` is the latest read, if any; `fallback` is the gap for a totem whose
    /// effect was never seen.
    pub fn is_due(&mut self, now: Instant, world: Option<&WorldState>, fallback: Duration) -> bool {
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        let blocked = self.hunt_blocks(world);
        let Some(last) = self.last_use else {
            return !blocked;
        };
        if self.hunt.is_some() {
            // The hunt this totem called is over. One that was never seen waits the fallback, so no totem is wasted
            // on a zone whose name is not known.
            let since = now.saturating_duration_since(last);
            return !blocked && since >= if self.hunt_seen { MIN_GAP } else { fallback.max(MIN_GAP) };
        }
        let since = now.saturating_duration_since(last);
        if let (Some(before), Some(world)) = (self.before.as_ref(), world) {
            let only = self.only;
            let changed = Part::ALL.into_iter().filter(|part| only.is_none_or(|only| only == *part)).find(|part| {
                let (was, is) = (part.read(before), part.read(world));
                !was.is_empty() && !is.is_empty() && was != is
            });
            match (changed, &self.candidate) {
                (Some(part), Some((seen, value, at))) if *seen == part && value == part.read(world) => {
                    if now.saturating_duration_since(*at) >= EFFECT_HOLD {
                        log::info!("Auto totem: the totem set the {} to {value}, it is used again when that ends", part.label());
                        self.effect = Some((part, value.clone()));
                        self.before = None;
                        self.candidate = None;
                    }
                }
                (Some(part), _) => self.candidate = Some((part, part.read(world).to_string(), now)),
                (None, _) => self.candidate = None,
            }
            if self.before.is_some() && since >= EFFECT_WATCH {
                log::info!("Auto totem: no change was seen after the totem, it is used again every {} min", fallback.as_secs() / 60);
                self.before = None;
                self.candidate = None;
            }
        }
        if since < MIN_GAP || self.before.is_some() {
            return false;
        }
        match (&self.effect, world) {
            (Some((part, value)), Some(world)) => {
                let now_value = part.read(world);
                !now_value.is_empty() && now_value != value
            }
            (Some(_), None) => false,
            (None, _) => since >= fallback || self.changed,
        }
    }

    /// True while the effect of the last use is still being looked for. Another totem used then would be taken
    /// for this one's effect, so it waits.
    pub fn is_watching(&self) -> bool {
        self.before.is_some()
    }

    /// Whether a run is due for a totem used every `gap`, whatever its effect.
    pub fn is_due_every(&self, now: Instant, gap: Duration) -> bool {
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        self.last_use.is_none_or(|last| now.saturating_duration_since(last) >= gap.max(MIN_GAP))
    }

    /// A run has used the totem; `world` is the read from just before it.
    pub fn used(&mut self, now: Instant, world: Option<&WorldState>) {
        self.last_use = Some(now);
        self.retry_at = None;
        self.changed = false;
        self.hunt_seen = false;
        // A hunt totem changes no weather, time or event, so nothing is looked for there.
        self.before = world.filter(|_| self.hunt.is_none()).cloned();
        self.candidate = None;
        if self.before.is_some() {
            self.effect = None;
        }
    }

    /// A run could not use the totem: the next try waits.
    pub fn failed(&mut self, now: Instant) {
        self.retry_at = Some(now + FAILED_GAP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_hold_a_totem_back_until_the_world_allows_it() {
        let world = |cycle: &str, weather: &str, event: &str| WorldState {
            cycle: cycle.into(),
            weather: weather.into(),
            event: event.into(),
            admin_event: NOTHING.into(),
            ..WorldState::default()
        };
        let free = TotemRule::default();
        assert!(allows(&free, None), "no conditions: always");
        let night = TotemRule { time: TimeOfDay::Night, ..TotemRule::default() };
        assert!(!allows(&night, None), "the time is not read yet");
        assert!(allows(&night, Some(&world("Night", "Clear", NOTHING))));
        assert!(!allows(&night, Some(&world("Day", "Clear", NOTHING))));
        let dry = TotemRule { not_weather: "rain".into(), ..TotemRule::default() };
        assert!(!allows(&dry, Some(&world("Day", "Rain", NOTHING))));
        assert!(allows(&dry, Some(&world("Day", "Foggy", NOTHING))));
        let calm = TotemRule { skip_events: true, ..TotemRule::default() };
        assert!(!allows(&calm, Some(&world("Day", "Clear", "Shiny Surge"))));
        assert!(allows(&calm, Some(&world("Day", "Clear", NOTHING))));
        assert!(allows(&calm, Some(&world("Day", "Clear", ""))), "an unread event does not hold it back");
    }

    #[test]
    fn a_sundial_is_known_by_the_time_it_sets_not_a_weather_change_before_it() {
        let t0 = Instant::now();
        let world = |cycle: &str, weather: &str| WorldState { cycle: cycle.into(), weather: weather.into(), event: NOTHING.into(), ..WorldState::default() };
        let mut keeper = Keeper::default();
        keeper.name("Sundial Totem");
        keeper.used(t0, Some(&world("Day", "Clear")));
        // Read live 2026-12-21: the weather changed 20 s after the use, the time only after a minute.
        let at = |s: u64| t0 + Duration::from_secs(s);
        for s in 20..60 {
            keeper.is_due(at(s), Some(&world("Day", "Rain")), Duration::from_secs(3600));
        }
        assert!(keeper.effect.is_none(), "the weather is not a Sundial's effect");
        for s in 60..80 {
            keeper.is_due(at(s), Some(&world("Night", "Rain")), Duration::from_secs(3600));
        }
        assert_eq!(keeper.effect, Some((Part::Cycle, "Night".to_string())));
    }

    #[test]
    fn a_hunt_totem_waits_for_its_hunt_to_end_and_never_goes_while_it_is_up() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let zones = |names: &[&str]| WorldState { spawns: Some(names.iter().map(|name| name.to_string()).collect()), ..WorldState::default() };
        let hour = Duration::from_secs(3600);
        for (totem, zone) in [("Megalodon Hunt Totem", "Megalodon Default"), ("Kraken Hunt Totem", "Kraken Pool"), ("Colossal Dragon Hunt Totem", "Colossal Blue Dragon")] {
            let mut keeper = Keeper::default();
            keeper.name(totem);
            assert!(!keeper.is_due(at(0), None, hour), "the hunts are not read yet");
            assert!(!keeper.is_due(at(0), Some(&zones(&["Whales", zone])), hour), "{totem}: its hunt is up already");
            assert!(keeper.is_due(at(1), Some(&zones(&["Whales"])), hour));
            keeper.used(at(1), Some(&zones(&["Whales"])));
            assert!(!keeper.is_watching(), "other totems need not wait");
            assert!(!keeper.is_due(at(30), Some(&zones(&[zone])), hour));
            assert!(!keeper.is_due(at(600), Some(&zones(&[zone])), hour));
            assert!(keeper.is_due(at(700), Some(&zones(&[])), hour), "{totem}: the hunt is over");
        }
        let mut unseen = Keeper::default();
        unseen.name("Scylla Hunt Totem");
        unseen.used(t0, None);
        assert!(!unseen.is_due(at(600), Some(&zones(&[])), hour), "a hunt never seen does not eat the totems");
        assert!(unseen.is_due(at(3600), Some(&zones(&[])), hour));
        assert_eq!(named_hunt("Sundial Totem"), None);
    }

    #[test]
    fn a_totem_used_every_few_minutes_waits_that_long() {
        let t0 = Instant::now();
        let mut keeper = Keeper::default();
        assert!(keeper.is_due_every(t0, Duration::from_secs(600)));
        keeper.used(t0, None);
        assert!(!keeper.is_due_every(t0 + Duration::from_secs(599), Duration::from_secs(600)));
        assert!(keeper.is_due_every(t0 + Duration::from_secs(600), Duration::from_secs(600)));
    }
    use crate::coords::ClientRect;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TICK: Duration = Duration::from_millis(8);

    #[derive(Debug, Clone, PartialEq)]
    enum Sent {
        Key(Key),
        Move(i32, i32),
        Down,
        Up,
        Typed(String),
    }

    struct World {
        held: String,
        /// The hotbar, slot 1 first.
        hotbar: Vec<String>,
        foreground: bool,
        /// Keys that do nothing.
        dead_keys: bool,
        rod_key_dead: bool,
        used: u32,
        sent: Vec<Sent>,
        down: bool,
        cursor: ScreenPoint,
        inventory: bool,
        /// The items in the inventory, whose tiles show when the search matches them.
        bag: Vec<String>,
        search: String,
        focused: bool,
        /// A click on the search box does not focus it.
        box_dead: bool,
    }

    const SEARCH_BOX: Rect = Rect { x: 500.0, y: 100.0, w: 200.0, h: 20.0 };
    const CLOSE_BUTTON: Rect = Rect { x: 900.0, y: 80.0, w: 30.0, h: 20.0 };

    impl World {
        fn tile(&self, name: &str) -> Option<Rect> {
            if !self.inventory || self.search.is_empty() {
                return None;
            }
            let index = self.bag.iter().position(|item| item.eq_ignore_ascii_case(name) && item.to_lowercase().contains(&self.search.to_lowercase()))?;
            Some(Rect { x: 300.0 + 70.0 * index as f32, y: 300.0, w: 66.0, h: 66.0 })
        }
    }

    impl World {
        fn new() -> Self {
            World {
                held: "Noiseform".into(),
                hotbar: vec!["Propensity Spirit Noiseform".into(), "Steady Harpoon Gun".into(), "Sundial Totem".into()],
                foreground: true,
                dead_keys: false,
                rod_key_dead: false,
                used: 0,
                sent: Vec::new(),
                down: false,
                cursor: ScreenPoint { x: 0, y: 0 },
                inventory: false,
                bag: vec!["Relic".into(), "Aurora Totem".into(), "Poseidon's Wrath Totem".into()],
                search: "relic".into(),
                focused: false,
                box_dead: false,
            }
        }
    }

    #[derive(Clone)]
    struct Shared(Rc<RefCell<World>>);

    impl TotemGame for Shared {
        fn held_tool(&mut self) -> Option<String> {
            Some(self.0.borrow().held.clone())
        }
        fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
            let world = self.0.borrow();
            // Listed out of order, as the game lists them.
            Some(world.hotbar.iter().enumerate().rev().map(|(index, text)| (Some(index as f32 * 70.0), text.clone())).collect())
        }
        fn inventory_open(&mut self) -> bool {
            self.0.borrow().inventory
        }
        fn inventory_tile(&mut self, name: &str) -> Option<Rect> {
            self.0.borrow().tile(name)
        }
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((1000.0, 800.0))
        }
    }

    impl SearchGame for Shared {
        fn search_box(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then_some(SEARCH_BOX)
        }
        fn search_text(&mut self) -> Option<String> {
            Some(self.0.borrow().search.clone())
        }
        fn search_focused(&mut self) -> Option<bool> {
            let world = self.0.borrow();
            Some(world.inventory && world.focused)
        }
        fn shown_items(&mut self) -> Vec<String> {
            let world = self.0.borrow();
            world.bag.iter().filter(|item| world.tile(item).is_some()).cloned().collect()
        }
        fn close_button(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then_some(CLOSE_BUTTON)
        }
    }

    impl GameWindow for Shared {
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: 1000, h: 800 })
        }
        fn is_foreground(&self) -> bool {
            self.0.borrow().foreground
        }
        fn cursor(&self) -> Option<ScreenPoint> {
            None
        }
    }

    impl InputSink for Shared {
        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Key(key));
            if world.dead_keys {
                return Ok(());
            }
            if key == Key::Backspace && world.focused {
                world.search.pop();
                return Ok(());
            }
            if key == Key::G && world.focused {
                world.search.push('g');
                return Ok(());
            }
            if key == Key::G {
                world.inventory = !world.inventory;
                world.focused = false;
                return Ok(());
            }
            if key == ROD_KEY {
                if !world.rod_key_dead {
                    world.held = "Noiseform".into();
                }
            } else if let Some(text) = (1..=9).find(|&slot| Key::digit(slot) == Some(key)).and_then(|slot| world.hotbar.get(slot - 1).cloned()) {
                world.held = text;
            }
            Ok(())
        }
        fn move_cursor(&mut self, point: ScreenPoint) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Move(point.x, point.y));
            world.cursor = point;
            Ok(())
        }
        fn type_text(&mut self, text: &str) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Typed(text.to_string()));
            if world.focused {
                world.search.push_str(text);
            }
            Ok(())
        }
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Down);
            world.down = true;
            let at = world.cursor;
            let inside = |r: Rect| (r.x..=r.x + r.w).contains(&(at.x as f32)) && (r.y..=r.y + r.h).contains(&(at.y as f32));
            if world.inventory {
                if inside(CLOSE_BUTTON) {
                    world.inventory = false;
                    world.focused = false;
                    return Ok(());
                }
                world.focused = !world.box_dead && inside(SEARCH_BOX);
                let picked = world.bag.clone().into_iter().find(|item| world.tile(item).is_some_and(inside));
                if let Some(item) = picked {
                    world.held = item;
                }
                return Ok(());
            }
            if world.held.ends_with("Totem") {
                world.used += 1;
            }
            Ok(())
        }
        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Up);
            world.down = false;
            Ok(())
        }
    }

    fn run(task: &mut Task, shared: &Shared) -> Progress {
        let (mut game, window, mut input) = (shared.clone(), shared.clone(), shared.clone());
        let mut now = Instant::now();
        for _ in 0..5000 {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input };
            let progress = task.update(now, &mut ports);
            if progress != Progress::Running {
                return progress;
            }
            now += TICK;
        }
        panic!("the run never ended");
    }

    fn shared(world: World) -> Shared {
        Shared(Rc::new(RefCell::new(world)))
    }

    #[test]
    fn the_totem_is_taken_from_its_hotbar_slot_used_once_and_the_rod_comes_back() {
        let world = shared(World::new());
        assert_eq!(run(&mut Task::new("Sundial Totem"), &world), Progress::Used);
        let w = world.0.borrow();
        assert_eq!(w.used, 1);
        assert_eq!(w.held, "Noiseform");
        assert!(!w.down, "the button is up");
        assert_eq!(w.sent.first(), Some(&Sent::Key(Key::Digit3)));
        assert_eq!(w.sent.iter().filter(|sent| **sent == Sent::Down).count(), 1);
        assert_eq!(w.sent.last(), Some(&Sent::Key(ROD_KEY)));
        assert!(w.sent.contains(&Sent::Move(500, 400)), "the click is in the middle of the game");
    }

    #[test]
    fn a_totem_not_on_the_hotbar_is_searched_in_the_inventory_taken_and_used_with_the_inventory_closed() {
        let world = shared(World::new());
        assert_eq!(run(&mut Task::new("Aurora Totem"), &world), Progress::Used);
        let w = world.0.borrow();
        assert_eq!((w.used, w.inventory, w.held.as_str(), w.search.as_str()), (1, false, "Noiseform", ""), "the box is emptied again");
        assert!(w.sent.contains(&Sent::Typed("aurora totem".into())));
        let backspaces = w.sent.iter().filter(|sent| **sent == Sent::Key(Key::Backspace)).count();
        assert_eq!(backspaces, "relic".len() + "aurora totem".len(), "the old search is cleared first, the new one after");
        assert_eq!(w.sent.iter().filter(|sent| **sent == Sent::Key(Key::G)).count(), 1, "opened with G, closed with its X");
    }

    #[test]
    fn a_name_with_an_apostrophe_is_searched_up_to_it() {
        let world = shared(World::new());
        assert_eq!(run(&mut Task::new("Poseidon's Wrath Totem"), &world), Progress::Used);
        assert!(world.0.borrow().sent.contains(&Sent::Typed("poseidon".into())));
    }

    #[test]
    fn a_totem_in_neither_place_is_never_used_and_the_inventory_is_closed_again() {
        let world = shared(World::new());
        let progress = run(&mut Task::new("Meteor Totem"), &world);
        assert_eq!(progress, Progress::Failed("no Meteor Totem in the inventory".into()));
        let w = world.0.borrow();
        assert_eq!((w.used, w.inventory, w.held.as_str()), (0, false, "Noiseform"));
        assert!(!w.focused, "the focus left the box before G");
    }

    #[test]
    fn a_search_box_that_does_not_take_the_name_ends_the_run_without_a_click_on_any_tile() {
        let mut w = World::new();
        w.box_dead = true;
        let world = shared(w);
        let progress = run(&mut Task::new("Aurora Totem"), &world);
        assert_eq!(progress, Progress::Failed("inventory search: the search box did not take the focus".into()));
        let w = world.0.borrow();
        assert_eq!((w.used, w.inventory, w.held.as_str()), (0, false, "Noiseform"));
        assert!(!w.sent.iter().any(|sent| matches!(sent, Sent::Typed(_) | Sent::Key(Key::Backspace))), "nothing is typed into a box without the focus");
        assert!(!w.focused, "the focus left the box before G");
    }

    #[test]
    fn a_totem_that_never_comes_to_hand_is_given_up_without_a_click() {
        let mut w = World::new();
        w.dead_keys = true;
        let world = shared(w);
        assert!(matches!(run(&mut Task::new("Sundial Totem"), &world), Progress::Failed(_)));
        let w = world.0.borrow();
        assert_eq!(w.sent.len(), EQUIP_TRIES as usize);
        assert!(!w.sent.contains(&Sent::Down));
    }

    #[test]
    fn a_game_not_in_front_is_not_touched() {
        let mut w = World::new();
        w.foreground = false;
        let world = shared(w);
        assert!(matches!(run(&mut Task::new("Sundial Totem"), &world), Progress::Failed(_)));
        assert!(world.0.borrow().sent.is_empty());
    }

    #[test]
    fn a_rod_that_does_not_come_back_is_left_to_the_fishing_loop() {
        let mut w = World::new();
        w.rod_key_dead = true;
        let world = shared(w);
        assert_eq!(run(&mut Task::new("Sundial Totem"), &world), Progress::Used);
        let w = world.0.borrow();
        assert_eq!(w.sent.iter().filter(|sent| **sent == Sent::Key(ROD_KEY)).count(), ROD_TRIES as usize);
    }

    #[test]
    fn hotbar_slots_go_by_their_left_edge() {
        let slots = vec![(Some(140.0), "Sundial Totem".to_string()), (Some(0.0), "Rod".into()), (None, "Aurora Totem".into())];
        assert_eq!(slot_of(&slots, "sundial totem "), Some(2));
        assert_eq!(slot_of(&slots, "Aurora Totem"), Some(3));
        assert_eq!(slot_of(&slots, "Tempest Totem"), None);
    }

    fn world(weather: &str, cycle: &str, event: &str) -> WorldState {
        WorldState { weather: weather.into(), cycle: cycle.into(), event: event.into(), ..WorldState::default() }
    }

    const FALLBACK: Duration = Duration::from_secs(600);

    #[test]
    fn the_first_run_is_due_at_once_and_a_learnt_effect_brings_the_next_when_it_ends() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        let day = world("Clear", "Day", "None");
        assert!(keeper.is_due(t0, Some(&day), FALLBACK));
        keeper.used(t0, Some(&day));
        let night = world("Clear", "Night", "None");
        assert!(!keeper.is_due(t0 + Duration::from_secs(5), Some(&night), FALLBACK), "sees the change");
        assert!(!keeper.is_due(t0 + Duration::from_secs(20), Some(&night), FALLBACK), "learns the effect once it held");
        assert!(!keeper.is_due(t0 + Duration::from_secs(300), Some(&night), FALLBACK), "the effect holds");
        assert!(!keeper.is_due(t0 + Duration::from_secs(300), Some(&world("Rain", "Night", "None")), FALLBACK), "other parts do not matter");
        assert!(keeper.is_due(t0 + Duration::from_secs(400), Some(&day), FALLBACK), "the time went back");
    }

    #[test]
    fn the_effect_is_not_asked_for_again_within_the_cooldown() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        let clear = world("Clear", "Day", "None");
        keeper.used(t0, Some(&clear));
        let rain = world("Rain", "Day", "None");
        assert!(!keeper.is_due(t0 + Duration::from_secs(2), Some(&rain), FALLBACK));
        assert!(!keeper.is_due(t0 + Duration::from_secs(15), Some(&rain), FALLBACK));
        assert!(!keeper.is_due(t0 + Duration::from_secs(30), Some(&clear), FALLBACK), "too soon");
        assert!(keeper.is_due(t0 + MIN_GAP, Some(&clear), FALLBACK));
    }

    #[test]
    fn a_totem_with_no_seen_effect_is_used_again_after_the_fallback_gap() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        let same = world("Clear", "Day", "None");
        keeper.used(t0, Some(&same));
        assert!(!keeper.is_due(t0 + EFFECT_WATCH, Some(&same), FALLBACK));
        assert!(!keeper.is_due(t0 + FALLBACK - Duration::from_secs(1), Some(&same), FALLBACK));
        assert!(keeper.is_due(t0 + FALLBACK, Some(&same), FALLBACK));
    }

    #[test]
    fn a_stray_change_or_an_unread_part_is_not_taken_for_the_effect() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        keeper.used(t0, Some(&world("", "Day", "None")));
        assert!(!keeper.is_due(t0 + Duration::from_secs(5), Some(&world("Clear", "Day", "None")), FALLBACK), "the weather was not read before");
        assert!(!keeper.is_due(t0 + Duration::from_secs(10), Some(&world("Clear", "Night", "None")), FALLBACK));
        assert!(!keeper.is_due(t0 + Duration::from_secs(12), Some(&world("Clear", "Day", "None")), FALLBACK), "went back at once");
        assert!(!keeper.is_due(t0 + Duration::from_secs(61), Some(&world("Clear", "Day", "None")), FALLBACK));
        assert!(!keeper.is_due(t0 + MIN_GAP, Some(&world("Clear", "Day", "None")), FALLBACK), "no effect learnt: the fallback gap");
        assert!(keeper.is_due(t0 + FALLBACK, Some(&world("Clear", "Day", "None")), FALLBACK));
    }

    #[test]
    fn a_new_totem_waits_only_for_the_cooldown() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        keeper.used(t0, None);
        keeper.reset();
        assert!(!keeper.is_due(t0 + Duration::from_secs(30), None, FALLBACK));
        assert!(keeper.is_due(t0 + MIN_GAP, None, FALLBACK));
    }

    #[test]
    fn a_run_that_ends_after_its_click_counts_as_used() {
        let world = shared(World::new());
        let (mut game, window, mut input) = (world.clone(), world.clone(), world.clone());
        let mut task = Task::new("Sundial Totem");
        let mut now = Instant::now();
        while !task.clicked {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input };
            assert_eq!(task.update(now, &mut ports), Progress::Running);
            now += TICK;
        }
        world.0.borrow_mut().foreground = false;
        now += SPIN_WAIT;
        let mut ports = Ports { game: &mut game, window: &window, input: &mut input };
        assert_eq!(task.update(now, &mut ports), Progress::Used);
        assert!(!world.0.borrow().down);
        assert_eq!(task.settle(Progress::Failed("the macro stopped".into())), Progress::Used);
    }

    #[test]
    fn a_totem_in_the_rod_slot_is_not_used() {
        let mut w = World::new();
        w.hotbar[0] = "Sundial Totem".into();
        let world = shared(w);
        assert!(matches!(run(&mut Task::new("Sundial Totem"), &world), Progress::Failed(reason) if reason.contains("slot 1")));
        assert!(world.0.borrow().sent.is_empty());
    }

    #[test]
    fn a_failed_run_waits_before_the_next_try() {
        let mut keeper = Keeper::default();
        let t0 = Instant::now();
        keeper.failed(t0);
        assert!(!keeper.is_due(t0 + Duration::from_secs(60), None, FALLBACK));
        assert!(keeper.is_due(t0 + FAILED_GAP, None, FALLBACK));
    }
}
