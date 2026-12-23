// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Rod swapper (experimental): holds the rod a rule asks for, swapping through the Equipment Bag between catches.
//!
//! The rules are a list, top first. The first rule whose time, weather and event conditions hold names the rod.
//! When several rules hold and each has an "every" time, their rods take turns, each kept for its own time.
//! When no rule holds, nothing is swapped.
//!
//! One swap is the game's own steps: the Equipment Bag's hotbar key, which holds the bag and opens its window;
//! the [Equip] button on the wanted rod's card, after scrolling the card row with the mouse wheel when the card is
//! cut off; a wait until that card says [Equipped]; then the rod's key (1) until the rod is back in the hand and
//! the window is gone. Only an Equip button that lies wholly inside the card row and the game window is clicked.

use std::time::{Duration, Instant};

use crate::aquarium::WheelSink;
use crate::coords::{self, ClientRect, ScreenPoint};
use crate::input::{InputError, InputSink, Key};
use crate::instance::Rect;
use crate::invsearch::{self, Search, SearchGame};
use crate::settings::{RodRule, TimeOfDay};
use crate::window::GameWindow;
use crate::world::{NOTHING, WorldState};

/// The hotbar tool that opens the Equipment Bag window.
pub const EQUIPMENT_BAG: &str = "Equipment Bag";
/// The text on the Equip button of the rod in use.
pub const EQUIPPED_LABEL: &str = "[Equipped]";
/// The text on the Equip button of every other rod: the only button the run clicks.
pub const EQUIP_LABEL: &str = "[Equip]";
/// The most time a whole run may take.
pub const RUN_CAP: Duration = Duration::from_secs(30);
/// How long the bag's window may take to show after its key.
const OPEN_WAIT: Duration = Duration::from_secs(4);
/// How long a key may take to show its effect before it is sent again.
const KEY_WAIT: Duration = Duration::from_millis(1500);
/// How often the bag's key is sent before the run gives up.
const OPEN_TRIES: u32 = 3;
/// How long the card may take to say [Equipped] after the click.
const EQUIP_WAIT: Duration = Duration::from_secs(3);
/// How often the rod's key is sent at the end before the run gives up.
const CLOSE_TRIES: u32 = 5;
/// How long the window may stay open once the rod is back in the hand.
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// The most wheel notches one run sends.
const MAX_NOTCHES: u32 = 30;
/// Notches in a row that move nothing before the wheel turns the other way.
const STALL_NOTCHES: u32 = 3;
/// The wait after a notch before the card is read again.
const NOTCH_SETTLE: Duration = Duration::from_millis(90);
/// About how far one wheel notch moves the card row, in GUI pixels.
const NOTCH_PX: f32 = 100.0;
/// The most notches turned at once while the card is still far off.
const NOTCH_BURST: u32 = 3;
/// How often the cursor is put over the card row before the run gives up.
const AIM_TRIES: u32 = 3;
/// The cursor rests on a target this long before the click or the first notch, so Roblox sees it hover.
const HOVER: Duration = Duration::from_millis(200);
const CLICK_HOLD: Duration = Duration::from_millis(60);
/// How far the cursor may be from the target when the button goes down, in pixels.
const CURSOR_SLACK: i32 = 3;
/// How long the card search reads again before it gives up, so a window that only just opened gets its time.
const FIND_GRACE: Duration = Duration::from_millis(1500);
/// How far, in GUI pixels, the Equip button may move between the aim and the click.
const RECHECK_SLACK: f32 = 2.0;
/// Clicks called off because the button changed, before the run gives up.
const MAX_RECHECKS: u32 = 3;
/// How far, in GUI pixels, a card must move after a notch to count as moved.
const MOVE_SLACK: f32 = 0.5;
/// The bag gets this long to build its cards before the rod's name is searched.
const SEARCH_DELAY: Duration = Duration::from_millis(500);
/// How many times the bag is opened again when its window closes during Find.
const REOPENS: u32 = 2;

/// Whether `rule` holds in `world`. A time or weather condition holds only once that part of the world is read;
/// "only during events" holds only while a server or admin event is seen.
pub fn holds(rule: &RodRule, world: Option<&WorldState>) -> bool {
    let wants_time = rule.time != TimeOfDay::Any;
    let wants_weather = !rule.weather.trim().is_empty();
    if !wants_time && !wants_weather && !rule.event_only {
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
    let weather_ok = !wants_weather || world.weather.trim().eq_ignore_ascii_case(rule.weather.trim());
    let event_on = |text: &str| !text.trim().is_empty() && text.trim() != NOTHING;
    let event_ok = !rule.event_only || event_on(&world.event) || event_on(&world.admin_event);
    time_ok && weather_ok && event_ok
}

/// The rod the rules pick, and the place in the list of the rule that picked it (0 is the top).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub rod: String,
    pub rule: usize,
}

/// Picks the wanted rod from the rules and keeps the turns of rotating rods.
#[derive(Debug, Default)]
pub struct Picker {
    /// The rotating rod whose turn it is, and since when it is held. No time yet while the swap to it has not
    /// landed: the turn's clock starts when the rod is equipped.
    turn: Option<(String, Option<Instant>)>,
}

impl Picker {
    /// The rod the rules want now, or None when no rule holds. Rules whose rod is in `blocked` are skipped. When
    /// the first rule that holds has no "every" time, its rod is wanted. Otherwise the rules that hold and have an
    /// "every" time take turns, in list order, each kept for its own minutes once its rod is equipped.
    pub fn wanted(&mut self, rules: &[RodRule], world: Option<&WorldState>, now: Instant, blocked: &[String]) -> Option<Pick> {
        let is_blocked = |rod: &str| blocked.iter().any(|name| name.trim().eq_ignore_ascii_case(rod.trim()));
        let holding: Vec<(usize, &RodRule)> =
            rules.iter().enumerate().filter(|(_, rule)| !rule.rod.trim().is_empty() && !is_blocked(&rule.rod) && holds(rule, world)).collect();
        let &(first_index, first) = holding.first()?;
        if first.every_min == 0 {
            self.turn = None;
            return Some(Pick { rod: first.rod.trim().to_string(), rule: first_index });
        }
        let turns: Vec<(usize, &str, Duration)> = holding
            .iter()
            .filter(|(_, rule)| rule.every_min > 0)
            .map(|(index, rule)| (*index, rule.rod.trim(), Duration::from_secs(rule.every_min * 60)))
            .collect();
        let current = self.turn.as_ref().and_then(|(rod, since)| Some((turns.iter().position(|(_, name, _)| name.eq_ignore_ascii_case(rod))?, *since)));
        let index = match current {
            // The swap to this rod has not landed yet, so its time has not started.
            Some((index, None)) => index,
            Some((index, Some(since))) if now.saturating_duration_since(since) < turns[index].2 => index,
            Some((index, Some(_))) => {
                let next = (index + 1) % turns.len();
                self.turn = Some((turns[next].1.to_string(), None));
                log::debug!("Rod swap: the turn goes to {}", turns[next].1);
                next
            }
            None => {
                self.turn = Some((turns[0].1.to_string(), None));
                0
            }
        };
        Some(Pick { rod: turns[index].1.to_string(), rule: turns[index].0 })
    }

    /// `rod` is equipped now: the clock of its turn starts, if it has a turn that had not started.
    pub fn confirm(&mut self, rod: &str, now: Instant) {
        if let Some((turn, since)) = self.turn.as_mut()
            && since.is_none()
            && turn.eq_ignore_ascii_case(rod.trim())
        {
            *since = Some(now);
        }
    }
}

/// One rod card of the Equipment Bag, as the run sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RodCard {
    /// The card's Equip button.
    pub button: Rect,
    /// The button says [Equipped].
    pub equipped: bool,
    /// The button is a real button that says exactly [Equip]: the only kind the run ever clicks.
    pub clickable: bool,
}

/// The game as a swap run sees it.
pub trait RodSwapGame {
    /// The name of the tool in the hand, empty for an empty hand, None when it cannot be read.
    fn held_tool(&mut self) -> Option<String>;
    /// The hotbar's slots as (left edge, item name). None without a hotbar.
    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>>;
    /// Whether the hand holds the rod. None when it cannot be read.
    fn rod_in_hand(&mut self) -> Option<bool>;
    /// The Equipment Bag's window shows.
    fn equipment_open(&mut self) -> bool;
    /// The card row (its ScrollingFrame), only while the window and its Rods page show.
    fn rod_list(&mut self) -> Option<Rect>;
    /// The card of the rod named `rod` (letter case aside), only while the window shows.
    fn rod_card(&mut self, rod: &str) -> Option<RodCard>;
    /// The names of the cards the row holds now, left to right. The game builds only the cards near the view,
    /// so a rod scrolled far off has no card until the row is scrolled toward it.
    fn rod_names(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The bag's rod search box, in GUI pixels, only while the window shows it in full.
    fn rod_search_box(&mut self) -> Option<Rect> {
        None
    }
    /// The text in the rod search box. None when it cannot be read.
    fn rod_search_text(&mut self) -> Option<String> {
        None
    }
    /// Whether the rod search box has the keyboard focus. None when that cannot be read.
    fn rod_search_focused(&mut self) -> Option<bool> {
        None
    }
    /// The rod search box's raw CursorPosition, as `SearchGame::search_cursor`.
    fn rod_search_cursor(&mut self) -> Option<i32> {
        None
    }
    fn viewport(&mut self) -> Option<(f32, f32)>;
}

/// The bag's rod search box as the shared search machine sees it: the cards left are the row's names.
struct RodSearch<'a>(&'a mut dyn RodSwapGame);

impl SearchGame for RodSearch<'_> {
    fn search_box(&mut self) -> Option<Rect> {
        self.0.rod_search_box()
    }
    fn search_text(&mut self) -> Option<String> {
        self.0.rod_search_text()
    }
    fn search_focused(&mut self) -> Option<bool> {
        self.0.rod_search_focused()
    }
    fn search_cursor(&mut self) -> Option<i32> {
        self.0.rod_search_cursor()
    }
    fn shown_items(&mut self) -> Vec<String> {
        self.0.rod_names()
    }
    fn close_button(&mut self) -> Option<Rect> {
        None
    }
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn RodSwapGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
    pub wheel: &'a mut dyn WheelSink,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The wanted rod is equipped now and back in the hand.
    Swapped { rod: String },
    /// The wanted rod's card already said [Equipped]; the rod is back in the hand.
    AlreadyEquipped { rod: String },
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Running,
    Done(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// The bag's key, until its window shows.
    Open,
    /// The wanted card: clicked when its button is wholly shown, otherwise its name is searched, then the row
    /// is scrolled.
    Find,
    /// The rod's name goes into the bag's search box, so its card is built and first in the row.
    Search,
    /// The cursor was put over the card row; the notch goes once it rested there.
    Aim { until: Instant },
    /// A notch was sent; the card is read again after the row settled.
    Settle { until: Instant, before: f32 },
    /// The Equip button was clicked; the card should say [Equipped].
    Confirm { since: Instant },
    /// The rod's key, until the rod is in the hand and the window is gone.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Click {
    /// `button` is the Equip button's rectangle as it was read when the click was aimed.
    Hover { at: ScreenPoint, button: Rect, until: Instant },
    Nudge { at: ScreenPoint, button: Rect, until: Instant },
    Down { until: Instant },
}

/// Which way the wheel turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wheel {
    Down,
    Up,
}

impl Wheel {
    fn other(self) -> Wheel {
        match self {
            Wheel::Down => Wheel::Up,
            Wheel::Up => Wheel::Down,
        }
    }
}

pub struct Task {
    rod: String,
    /// The rod equipped before the run, to find its hotbar slot if the new one is not on the hotbar yet.
    previous: Option<String>,
    step: Step,
    /// When the current step began, for its waits and its grace.
    step_started: Option<Instant>,
    sent_at: Option<Instant>,
    tries: u32,
    click: Option<Click>,
    /// When the bag's key was first sent.
    open_since: Option<Instant>,
    /// When the rod was first seen back in the hand with the window still open.
    rod_back_since: Option<Instant>,
    notches: u32,
    wheel: Option<Wheel>,
    /// Notches in a row that moved nothing.
    stalled: u32,
    /// The search box's machine while the run uses it.
    search: Option<Search>,
    /// The name was searched (or the search failed): the row is scrolled from here.
    searched: bool,
    /// A click on the search box: the cursor rests on `at` until `until`, then the button goes down.
    search_click: Option<(ScreenPoint, Instant, bool)>,
    /// Enter was pressed to take the focus off the search box.
    entered: bool,
    aims: u32,
    /// Clicks called off because the button changed while the cursor rested on it.
    rechecks: u32,
    /// The rod is back in the hand but the bag's window did not close.
    left_open: bool,
    /// Times the bag was opened again because its window closed while the card was looked for.
    reopens: u32,
    ending: Option<Outcome>,
    started: Option<Instant>,
}

impl Task {
    /// A run that equips `rod`, the name of its Equipment Bag card. `previous` is the rod equipped now, if known.
    pub fn new(rod: &str, previous: Option<&str>) -> Self {
        Self {
            rod: rod.trim().to_string(),
            previous: previous.map(|rod| rod.trim().to_string()),
            step: Step::Open,
            step_started: None,
            sent_at: None,
            tries: 0,
            click: None,
            open_since: None,
            rod_back_since: None,
            notches: 0,
            wheel: None,
            stalled: 0,
            search: None,
            searched: false,
            search_click: None,
            entered: false,
            aims: 0,
            rechecks: 0,
            left_open: false,
            reopens: 0,
            ending: None,
            started: None,
        }
    }

    pub fn rod(&self) -> &str {
        &self.rod
    }

    /// The rod came back to the hand, but the bag's window was still open when the run ended.
    pub fn left_open(&self) -> bool {
        self.left_open
    }

    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let started = *self.started.get_or_insert(now);
        let progress = if now.saturating_duration_since(started) >= RUN_CAP {
            self.fail("the swap took too long")
        } else {
            match self.step(now, ports) {
                Ok(progress) => progress,
                Err(error) => self.fail(format!("Windows refused an input: {error}")),
            }
        };
        if matches!(progress, Progress::Done(Outcome::Failed { .. })) {
            self.clean_up(ports);
        } else if progress != Progress::Running {
            self.release(ports.input);
        }
        progress
    }

    /// Ends the run from outside, as when the macro stopped or the run ran past its time: the button goes up and
    /// the rod's key takes the rod back.
    pub fn cancel(&mut self, reason: &str, ports: &mut Ports) -> Progress {
        let progress = self.fail(reason);
        self.clean_up(ports);
        progress
    }

    /// Lets the button go if a click holds it down. Safe to call at any time, more than once.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if matches!(self.click.take(), Some(Click::Down { .. })) {
            let _ = input.mouse_left_up();
        }
        if matches!(self.search_click.take(), Some((_, _, true))) {
            let _ = input.mouse_left_up();
        }
    }

    /// After a failure: the button goes up, and the rod's key is pressed once, only with Roblox in front and only
    /// when the hand is read and does not hold the rod. A key with the rod in hand would put it away, and with
    /// an unread hand nobody knows.
    fn clean_up(&mut self, ports: &mut Ports) {
        self.release(ports.input);
        if ports.window.is_foreground() && ports.game.rod_in_hand() == Some(false) && ports.game.rod_search_focused() != Some(true) {
            let key = self.rod_key(ports);
            log::debug!("Rod swap: clean-up presses the rod's key {key:?}");
            let _ = ports.input.tap_key(key);
        }
    }

    /// The rod's hotbar key: the slot that shows the wanted rod, else the rod equipped before, else 1.
    fn rod_key(&self, ports: &mut Ports) -> Key {
        let slots = ports.game.hotbar().unwrap_or_default();
        let names: Vec<&str> = std::iter::once(self.rod.as_str()).chain(self.previous.as_deref()).collect();
        rod_slot(&slots, &names).and_then(Key::digit).unwrap_or(Key::Digit1)
    }

    fn fail(&self, reason: impl Into<String>) -> Progress {
        let reason = reason.into();
        log::debug!("Rod swap: failing in step {:?}: {reason}", self.step);
        Progress::Done(Outcome::Failed { reason })
    }

    /// How long the current step has run.
    fn in_step(&mut self, now: Instant) -> Duration {
        now.saturating_duration_since(*self.step_started.get_or_insert(now))
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if let Some(click) = self.click {
            return self.press(now, click, ports);
        }
        if !ports.window.is_foreground() {
            return Ok(self.fail("Roblox is not in front"));
        }
        let in_step = self.in_step(now);
        match self.step {
            Step::Open => return self.open(now, in_step, ports),
            Step::Find => return self.find(now, in_step, ports),
            Step::Search => return self.drive_search(now, ports),
            Step::Aim { until } => {
                if now >= until {
                    return Ok(self.next(Step::Find));
                }
            }
            Step::Settle { until, before } => {
                if now >= until {
                    return Ok(self.settle(before, ports));
                }
            }
            Step::Confirm { since } => {
                let card = ports.game.rod_card(&self.rod);
                if card.is_some_and(|card| card.equipped) {
                    log::info!("Rod swap: the {} card says {EQUIPPED_LABEL}", self.rod);
                    return Ok(self.finish(Outcome::Swapped { rod: self.rod.clone() }));
                }
                if now.saturating_duration_since(since) >= EQUIP_WAIT {
                    return Ok(self.fail(format!("the {} card did not say {EQUIPPED_LABEL} after the click", self.rod)));
                }
            }
            Step::Close => return self.close(now, in_step, ports),
        }
        Ok(Progress::Running)
    }

    /// Holds the bag until its window shows. With the hand unread nothing is pressed: the bag's key toggles.
    fn open(&mut self, now: Instant, in_step: Duration, ports: &mut Ports) -> Result<Progress, InputError> {
        if ports.game.equipment_open() {
            log::debug!("Rod swap: the Equipment Bag is open");
            return Ok(self.next(Step::Find));
        }
        if self.open_since.is_some_and(|since| now.saturating_duration_since(since) >= OPEN_WAIT) {
            return Ok(self.fail("the Equipment Bag did not open"));
        }
        let Some(held) = ports.game.held_tool() else {
            if in_step >= OPEN_WAIT {
                return Ok(self.fail("the hand cannot be read"));
            }
            return Ok(Progress::Running);
        };
        if self.open_since.is_none() && names_rod(&held, &self.rod) {
            // The wanted rod is already in the hand: the bag is not opened at all.
            log::info!("Rod swap: the {} is already in the hand", self.rod);
            return Ok(Progress::Done(Outcome::AlreadyEquipped { rod: self.rod.clone() }));
        }
        if held.trim().eq_ignore_ascii_case(EQUIPMENT_BAG) || !self.due(now, KEY_WAIT) {
            return Ok(Progress::Running);
        }
        if self.tries >= OPEN_TRIES {
            return Ok(self.fail("the Equipment Bag did not come to the hand"));
        }
        let Some(slots) = ports.game.hotbar() else {
            return Ok(self.fail("the hotbar cannot be read"));
        };
        let Some(key) = bag_slot(&slots).and_then(Key::digit) else {
            return Ok(self.fail("the Equipment Bag is not in the hotbar"));
        };
        log::debug!("Rod swap: tapping {key:?} for the Equipment Bag (try {})", self.tries + 1);
        ports.input.tap_key(key)?;
        self.open_since.get_or_insert(now);
        self.sent(now);
        Ok(Progress::Running)
    }

    /// Fails with `reason` once the step has had its grace, so a window that only just opened is read again.
    fn after_grace(&self, in_step: Duration, reason: String) -> Progress {
        if in_step < FIND_GRACE { Progress::Running } else { self.fail(reason) }
    }

    /// Clicks the wanted card's Equip button when it is wholly shown, or scrolls the card row toward it.
    fn find(&mut self, now: Instant, in_step: Duration, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.equipment_open() {
            // The window showed for a moment and closed again (a toggle, or the hand changed): open it again
            // rather than give up without searching.
            if in_step < FIND_GRACE {
                return Ok(Progress::Running);
            }
            if self.reopens >= REOPENS {
                return Ok(self.fail("the Equipment Bag closed while the card was looked for"));
            }
            self.reopens += 1;
            log::info!("Rod swap: the Equipment Bag closed before the {} card was found, opening it again", self.rod);
            self.open_since = None;
            return Ok(self.next(Step::Open));
        }
        let Some(card) = ports.game.rod_card(&self.rod) else {
            // The row only builds the cards near its view: typing the name brings the card to the front.
            if !self.searched {
                if in_step < SEARCH_DELAY {
                    return Ok(Progress::Running);
                }
                return Ok(self.start_search());
            }
            return Ok(self.after_grace(in_step, format!("the Equipment Bag has no card named {}", self.rod)));
        };
        if card.equipped {
            log::info!("Rod swap: the {} is already equipped", self.rod);
            return Ok(self.finish(Outcome::AlreadyEquipped { rod: self.rod.clone() }));
        }
        let Some(list) = ports.game.rod_list() else {
            return Ok(self.after_grace(in_step, "the Rods page of the Equipment Bag does not show".into()));
        };
        let (Some(client), Some(viewport)) = (ports.window.client_rect(), ports.game.viewport()) else {
            return Ok(self.after_grace(in_step, "the game window cannot be measured".into()));
        };
        if !card.clickable {
            return Ok(self.after_grace(in_step, format!("the {} card's button does not say {EQUIP_LABEL}", self.rod)));
        }
        if !spans(card.button.y, card.button.h, list.y, list.h) {
            return Ok(self.fail(format!("the {} card's button is cut off at the top or bottom", self.rod)));
        }
        let need = horizontal_need(card.button, list);
        if need == 0.0 {
            let Some(at) = clickable_point(card.button, client, viewport) else {
                return Ok(self.fail(format!("the {} card's button is outside the game window", self.rod)));
            };
            log::debug!("Rod swap: aiming at the {} card's Equip button at {at:?}", self.rod);
            ports.input.glide_cursor(at)?;
            self.click = Some(Click::Hover { at, button: card.button, until: now + HOVER });
            return Ok(Progress::Running);
        }
        if !self.searched {
            if in_step < SEARCH_DELAY {
                return Ok(Progress::Running);
            }
            return Ok(self.start_search());
        }
        self.wheel.get_or_insert(if need < 0.0 { Wheel::Down } else { Wheel::Up });
        log::debug!("Rod swap: the {} card is {need:.0} px out of view (notch {})", self.rod, self.notches + 1);
        self.notch_row(now, ports, card.button.x, need)
    }

    /// Turns the wheel one notch over the card row in the chosen way, after putting the cursor there.
    fn notch_row(&mut self, now: Instant, ports: &mut Ports, before: f32, need: f32) -> Result<Progress, InputError> {
        if self.notches >= MAX_NOTCHES {
            return Ok(self.fail(format!("{MAX_NOTCHES} wheel notches did not bring the {} card into view", self.rod)));
        }
        let Some(list) = ports.game.rod_list() else {
            return Ok(self.fail("the Rods page of the Equipment Bag does not show"));
        };
        let (Some(client), Some(viewport)) = (ports.window.client_rect(), ports.game.viewport()) else {
            return Ok(self.fail("the game window cannot be measured"));
        };
        let Some(over) = coords::gui_to_screen((list.x + list.w / 2.0, list.y + list.h / 2.0), client, viewport).filter(|&point| coords::contains(client, point))
        else {
            return Ok(self.fail("the card row is outside the game window"));
        };
        let on_list = ports.window.cursor().is_some_and(|cursor| near(cursor, over));
        if !on_list {
            if self.aims >= AIM_TRIES {
                return Ok(self.fail("the mouse moved, so the card row was not scrolled"));
            }
            self.aims += 1;
            ports.input.glide_cursor(over)?;
            return Ok(self.next(Step::Aim { until: now + HOVER }));
        }
        // A card cut off on the right is brought in with the wheel turned down first, one on the left with it up.
        let wheel = self.wheel.unwrap_or(Wheel::Down);
        // Once a notch has shown the way is right, a card still far off gets a few notches at a time, leaving
        // at least one notch of room so the last ones are single.
        let far = (need.abs() / NOTCH_PX).floor() as u32;
        let burst = if self.notches > 0 && self.stalled == 0 { far.saturating_sub(1).clamp(1, NOTCH_BURST) } else { 1 }.min(MAX_NOTCHES - self.notches);
        for _ in 0..burst {
            match wheel {
                Wheel::Down => ports.wheel.scroll_notch_down()?,
                Wheel::Up => ports.wheel.scroll_notch_up()?,
            }
        }
        self.notches += burst;
        Ok(self.next(Step::Settle { until: now + NOTCH_SETTLE, before }))
    }

    /// After a notch: turns the wheel the other way when the card moved the wrong way, or when it did not move
    /// for `STALL_NOTCHES` notches in a row, then looks for the card again.
    fn settle(&mut self, before: f32, ports: &mut Ports) -> Progress {
        let (Some(card), Some(list)) = (ports.game.rod_card(&self.rod), ports.game.rod_list()) else {
            return self.next(Step::Find);
        };
        let moved = card.button.x - before;
        let need = horizontal_need(card.button, list);
        if moved.abs() <= MOVE_SLACK {
            self.stalled += 1;
            if self.stalled >= STALL_NOTCHES {
                self.turn_wheel("did not move");
            }
        } else {
            self.stalled = 0;
            // The card moved, but away from where it has to go.
            if need != 0.0 && moved.signum() != need.signum() {
                self.turn_wheel("moved the wrong way");
            }
        }
        self.next(Step::Find)
    }

    fn start_search(&mut self) -> Progress {
        log::debug!("Rod swap: searching the Equipment Bag for {}", self.rod);
        self.search = Some(Search::new(&self.rod));
        self.next(Step::Search)
    }

    /// Runs the search box's machine. Nothing is typed unless memory shows the box has the focus. When the
    /// search ends, or fails, Find looks again (and scrolls if the card still does not show).
    fn drive_search(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.equipment_open() {
            return Ok(self.fail("the Equipment Bag closed while it was searched"));
        }
        if let Some((at, until, down)) = self.search_click {
            if now < until {
                return Ok(Progress::Running);
            }
            if down {
                ports.input.mouse_left_up()?;
                self.search_click = None;
                return Ok(Progress::Running);
            }
            let on_target = ports.window.cursor().is_some_and(|cursor| near(cursor, at));
            if !on_target {
                self.search_click = None;
                return Ok(self.search_ended("the mouse moved before the search box was clicked".into()));
            }
            ports.input.mouse_left_down()?;
            self.search_click = Some((at, now + CLICK_HOLD, true));
            return Ok(Progress::Running);
        }
        let Some(search) = self.search.as_mut() else {
            return Ok(self.next(Step::Find));
        };
        match search.step(now, &mut RodSearch(&mut *ports.game)) {
            invsearch::Action::Wait => {}
            invsearch::Action::Click(_, (x, y)) => {
                let (Some(client), Some(viewport)) = (ports.window.client_rect(), ports.game.viewport()) else {
                    return Ok(self.search_ended("the game window cannot be measured".into()));
                };
                let Some(at) = coords::gui_to_screen((x, y), client, viewport).filter(|&point| coords::contains(client, point)) else {
                    return Ok(self.search_ended("the search box is outside the game window".into()));
                };
                ports.input.glide_cursor(at)?;
                self.search_click = Some((at, now + HOVER, false));
            }
            invsearch::Action::Key(key) => ports.input.tap_key(key)?,
            invsearch::Action::SelectAll => ports.input.select_all()?,
            invsearch::Action::Type(text) => {
                log::debug!("Rod swap: typing {text:?} into the Equipment Bag's search box");
                ports.input.type_text(&text)?;
            }
            invsearch::Action::Found(shown) => {
                log::debug!("Rod swap: the search shows {shown:?}");
                self.search = None;
                self.searched = true;
                return Ok(self.next(Step::Find));
            }
            invsearch::Action::Failed(reason) => return Ok(self.search_ended(reason)),
            other => return Ok(self.search_ended(format!("the search ended with {other:?}"))),
        }
        Ok(Progress::Running)
    }

    fn search_ended(&mut self, reason: String) -> Progress {
        log::info!("Rod swap: Equipment Bag search: {reason}; scrolling the row instead");
        self.search = None;
        self.searched = true;
        self.next(Step::Find)
    }

    fn turn_wheel(&mut self, why: &str) {
        let turned = self.wheel.unwrap_or(Wheel::Down).other();
        log::debug!("Rod swap: the card {why}, the wheel turns {turned:?}");
        self.wheel = Some(turned);
        self.stalled = 0;
    }

    /// Takes the rod back with its key until it is in the hand and the bag's window is gone. With the hand
    /// unread nothing is pressed, since the key would put a held rod away.
    fn close(&mut self, now: Instant, in_step: Duration, ports: &mut Ports) -> Result<Progress, InputError> {
        let open = ports.game.equipment_open();
        let ending = |task: &mut Self| task.ending.take().unwrap_or(Outcome::Swapped { rod: task.rod.clone() });
        match ports.game.rod_in_hand() {
            Some(true) => {
                if !open {
                    return Ok(Progress::Done(ending(self)));
                }
                // The key would put the rod away again, so the window gets time to close.
                let since = *self.rod_back_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= CLOSE_WAIT {
                    // The rod is equipped and in the hand: the swap worked, only the window stayed.
                    log::warn!("Rod swap: the rod is back in the hand but the Equipment Bag window stayed open");
                    self.left_open = true;
                    return Ok(Progress::Done(ending(self)));
                }
                return Ok(Progress::Running);
            }
            None => {
                self.rod_back_since = None;
                if in_step >= CLOSE_WAIT * 2 {
                    return Ok(self.fail("the hand cannot be read"));
                }
                return Ok(Progress::Running);
            }
            Some(false) => self.rod_back_since = None,
        }
        if !self.due(now, KEY_WAIT) {
            return Ok(Progress::Running);
        }
        if ports.game.rod_search_focused() == Some(true) {
            // The key would go into the search box, so Enter takes the focus off it first. With the rod already
            // equipped no card is clicked, and nothing else would.
            if !self.entered {
                self.entered = true;
                log::debug!("Rod swap: Enter takes the focus off the search box");
                ports.input.tap_key(Key::Enter)?;
            }
            if in_step >= CLOSE_WAIT * 2 {
                return Ok(self.fail("the search box kept the focus, so the rod's key was not pressed"));
            }
            return Ok(Progress::Running);
        }
        if self.tries >= CLOSE_TRIES {
            return Ok(self.fail("the rod did not come back to the hand"));
        }
        let key = self.rod_key(ports);
        log::debug!("Rod swap: tapping the rod's key {key:?} (try {})", self.tries + 1);
        ports.input.tap_key(key)?;
        self.sent(now);
        Ok(Progress::Running)
    }

    /// Takes the rod back before the run ends with `ending`.
    fn finish(&mut self, ending: Outcome) -> Progress {
        self.ending = Some(ending);
        self.next(Step::Close)
    }

    fn next(&mut self, step: Step) -> Progress {
        log::debug!("Rod swap: step {:?} -> {step:?}", self.step);
        self.step = step;
        self.step_started = None;
        self.sent_at = None;
        self.tries = 0;
        Progress::Running
    }

    fn due(&self, now: Instant, wait: Duration) -> bool {
        self.sent_at.is_none_or(|sent| now.saturating_duration_since(sent) >= wait)
    }

    fn sent(&mut self, now: Instant) {
        self.sent_at = Some(now);
        self.tries += 1;
    }

    /// Whether the Equip button, read again now, is still the one aimed at: the window open, the same rectangle
    /// to `RECHECK_SLACK`, still saying [Equip], and still wholly inside the card row and the game window.
    fn still_clickable(&self, aimed: Rect, ports: &mut Ports) -> bool {
        if !ports.game.equipment_open() {
            return false;
        }
        let (Some(card), Some(list), Some(client), Some(viewport)) =
            (ports.game.rod_card(&self.rod), ports.game.rod_list(), ports.window.client_rect(), ports.game.viewport())
        else {
            return false;
        };
        let same = [(card.button.x, aimed.x), (card.button.y, aimed.y), (card.button.w, aimed.w), (card.button.h, aimed.h)]
            .iter()
            .all(|(now, then)| (now - then).abs() <= RECHECK_SLACK);
        same && card.clickable
            && !card.equipped
            && horizontal_need(card.button, list) == 0.0
            && spans(card.button.y, card.button.h, list.y, list.h)
            && clickable_point(card.button, client, viewport).is_some()
    }

    fn press(&mut self, now: Instant, click: Click, ports: &mut Ports) -> Result<Progress, InputError> {
        self.click = match click {
            Click::Hover { at, button, until } if now >= until => {
                let nudged = ScreenPoint { x: at.x + 1, y: at.y };
                ports.input.move_cursor(nudged)?;
                Some(Click::Nudge { at: nudged, button, until: now + HOVER })
            }
            Click::Nudge { at, button, until } if now >= until => {
                // The button goes down only where it was aimed, with Roblox in front, on a button read again now.
                let on_target = ports.window.cursor().is_some_and(|cursor| near(cursor, at));
                log::debug!("Rod swap: button down at {at:?}, cursor on target {on_target}");
                if !ports.window.is_foreground() || !on_target {
                    self.click = None;
                    return Ok(self.fail("the mouse moved or Roblox left the front, so the click was not made"));
                }
                if !self.still_clickable(button, ports) {
                    self.click = None;
                    self.rechecks += 1;
                    if self.rechecks > MAX_RECHECKS {
                        return Ok(self.fail(format!("the {} card's button kept changing, so it was not clicked", self.rod)));
                    }
                    log::debug!("Rod swap: the Equip button changed while aiming, looking again");
                    return Ok(self.next(Step::Find));
                }
                ports.input.mouse_left_down()?;
                self.step = Step::Confirm { since: now };
                self.step_started = None;
                Some(Click::Down { until: now + CLICK_HOLD })
            }
            Click::Down { until } if now >= until => {
                ports.input.mouse_left_up()?;
                None
            }
            waiting => Some(waiting),
        };
        Ok(Progress::Running)
    }
}

/// The hotbar slot, counted from 1 at the left, of the Equipment Bag. Slots are put in order by their left edge;
/// a slot with no readable place goes last.
pub fn bag_slot(slots: &[(Option<f32>, String)]) -> Option<usize> {
    let mut order: Vec<&(Option<f32>, String)> = slots.iter().collect();
    order.sort_by(|a, b| a.0.unwrap_or(f32::INFINITY).total_cmp(&b.0.unwrap_or(f32::INFINITY)));
    order.iter().position(|(_, name)| name.trim().eq_ignore_ascii_case(EQUIPMENT_BAG)).map(|index| index + 1)
}

/// The hotbar slot, counted from 1 at the left, whose text ends with the first of `rods` that one shows (a slot
/// text carries enchant words in front of the rod's name).
pub fn rod_slot(slots: &[(Option<f32>, String)], rods: &[&str]) -> Option<usize> {
    let mut order: Vec<&(Option<f32>, String)> = slots.iter().collect();
    order.sort_by(|a, b| a.0.unwrap_or(f32::INFINITY).total_cmp(&b.0.unwrap_or(f32::INFINITY)));
    let tidy = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    rods.iter().filter(|rod| !rod.trim().is_empty()).find_map(|rod| {
        let rod = tidy(rod);
        order.iter().position(|(_, text)| tidy(text).ends_with(&rod)).map(|index| index + 1)
    })
}

/// Whether a tool or slot text names `rod`: it ends with the rod's name (enchant words may come in front).
fn names_rod(text: &str, rod: &str) -> bool {
    let tidy = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let (text, rod) = (tidy(text), tidy(rod));
    !rod.is_empty() && (text == rod || text.ends_with(&format!(" {rod}")))
}

/// Whether the span `start..start + length` lies inside `outer..outer + outer_length`, to half a pixel.
fn spans(start: f32, length: f32, outer: f32, outer_length: f32) -> bool {
    start >= outer - MOVE_SLACK && start + length <= outer + outer_length + MOVE_SLACK
}

/// How far, and which way, the button has to move sideways to lie wholly inside the row: positive to the right,
/// negative to the left, 0 when it is inside.
fn horizontal_need(button: Rect, list: Rect) -> f32 {
    if spans(button.x, button.w, list.x, list.w) {
        0.0
    } else if button.x < list.x {
        list.x - button.x
    } else {
        (list.x + list.w) - (button.x + button.w)
    }
}

/// The middle of `button` on the screen, only when the whole button lies inside the game window.
fn clickable_point(button: Rect, client: ClientRect, viewport: (f32, f32)) -> Option<ScreenPoint> {
    let top_left = coords::gui_to_screen((button.x, button.y), client, viewport)?;
    let bottom_right = coords::gui_to_screen((button.x + button.w, button.y + button.h), client, viewport)?;
    let last_pixel = ScreenPoint { x: bottom_right.x - 1, y: bottom_right.y - 1 };
    if !coords::contains(client, top_left) || !coords::contains(client, last_pixel) {
        return None;
    }
    coords::gui_to_screen((button.x + button.w / 2.0, button.y + button.h / 2.0), client, viewport)
}

fn near(a: ScreenPoint, b: ScreenPoint) -> bool {
    (a.x - b.x).abs() <= CURSOR_SLACK && (a.y - b.y).abs() <= CURSOR_SLACK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TICK: Duration = Duration::from_millis(10);
    /// The card row of the live game: 917 wide at x 439, cards 284 wide, the Equip button 200 wide in each.
    const LIST: Rect = Rect { x: 439.0, y: 353.0, w: 917.0, h: 531.0 };
    const CARD_W: f32 = 288.0;
    const BUTTON_Y: f32 = 800.0;
    /// How far one notch moves the row, in GUI pixels.
    const NOTCH_PX: f32 = 100.0;
    /// The bag's rod search box in the live game.
    const SEARCH: Rect = Rect { x: 1008.0, y: 305.0, w: 351.0, h: 27.0 };

    /// A small game: a hotbar with the rod and the bag, the bag's window with a row of rod cards, and the hand.
    struct World {
        rods: Vec<&'static str>,
        equipped: &'static str,
        held: &'static str,
        open: bool,
        /// How far the row is scrolled, in GUI pixels.
        scroll: f32,
        /// The wheel scrolls the other way than the run first tries.
        wheel_flipped: bool,
        /// The row does not scroll at all.
        stuck_row: bool,
        /// Clicking an Equip button does nothing.
        dead_buttons: bool,
        /// Where the down of each click landed, as the rod whose button it hit ("" for none).
        clicks: Vec<String>,
        keys: Vec<Key>,
        notches: u32,
        cursor: Option<ScreenPoint>,
        down: bool,
        foreground: bool,
        /// The hand cannot be read.
        hand_unknown: bool,
        /// The Equip buttons say something other than [Equip].
        wrong_label: bool,
        /// The cards show only after this many reads with the window open.
        late_cards: u32,
        /// The bag's window stays open when the rod's key is pressed.
        window_sticks: bool,
        /// At this cursor move the row scrolls by this much, or (with a None shift) the labels go wrong.
        upset_at_move: Option<(u32, Option<f32>)>,
        moves: u32,
        /// Like the game, the row builds only the cards within one card of its view.
        built_near_view: bool,
        /// The bag shows its rod search box.
        has_search: bool,
        search_text: String,
        search_focused: bool,
    }

    impl World {
        fn new(rods: &[&'static str], equipped: &'static str) -> Self {
            World {
                rods: rods.to_vec(),
                equipped,
                held: "Noiseform",
                open: false,
                scroll: 0.0,
                wheel_flipped: false,
                stuck_row: false,
                dead_buttons: false,
                clicks: Vec::new(),
                keys: Vec::new(),
                notches: 0,
                cursor: None,
                down: false,
                foreground: true,
                hand_unknown: false,
                wrong_label: false,
                late_cards: 0,
                window_sticks: false,
                upset_at_move: None,
                moves: 0,
                built_near_view: false,
                has_search: false,
                search_text: String::new(),
                search_focused: false,
            }
        }

        /// The indexes of the rods the search leaves in the row, in order.
        fn shown(&self) -> Vec<usize> {
            let needle = self.search_text.to_lowercase();
            (0..self.rods.len()).filter(|&index| self.rods[index].to_lowercase().contains(&needle)).collect()
        }

        fn built(&self, index: usize) -> bool {
            if !self.shown().contains(&index) {
                return false;
            }
            let rect = self.button(index);
            !self.built_near_view || (rect.x + rect.w > LIST.x - CARD_W && rect.x < LIST.x + LIST.w + CARD_W)
        }

        fn button(&self, index: usize) -> Rect {
            let shown = self.shown();
            let slot = shown.iter().position(|&at| at == index).unwrap_or(index);
            // Like a ScrollingFrame, a row that got shorter is never scrolled past its end.
            let scroll = self.scroll.clamp(0.0, (shown.len() as f32 * CARD_W - LIST.w).max(0.0));
            Rect { x: LIST.x + slot as f32 * CARD_W - scroll + 40.0, y: BUTTON_Y, w: 200.0, h: 40.0 }
        }

        fn notch(&mut self, down: bool) {
            self.notches += 1;
            if self.stuck_row || !self.open {
                return;
            }
            let forward = down != self.wheel_flipped;
            let most = (self.shown().len() as f32 * CARD_W - LIST.w).max(0.0);
            self.scroll = (self.scroll + if forward { NOTCH_PX } else { -NOTCH_PX }).clamp(0.0, most);
        }

        fn click(&mut self) {
            let Some(at) = self.cursor else { return };
            let (x, y) = (at.x as f32, at.y as f32);
            // A click anywhere takes the focus off the search box, one on it gives the focus to it.
            self.search_focused = self.has_search && self.open && (SEARCH.x..SEARCH.x + SEARCH.w).contains(&x) && (SEARCH.y..SEARCH.y + SEARCH.h).contains(&y);
            if self.search_focused {
                return;
            }
            let hit = self.shown().into_iter().filter(|&index| self.built(index)).find(|&index| {
                let rect = self.button(index);
                (rect.x..rect.x + rect.w).contains(&x) && (rect.y..rect.y + rect.h).contains(&y) && (LIST.x..LIST.x + LIST.w).contains(&x)
            });
            self.clicks.push(hit.map(|index| self.rods[index].to_string()).unwrap_or_default());
            if let Some(index) = hit
                && self.open
                && !self.dead_buttons
            {
                self.equipped = self.rods[index];
            }
        }
    }

    #[derive(Clone)]
    struct Shared(Rc<RefCell<World>>);

    impl RodSwapGame for Shared {
        fn held_tool(&mut self) -> Option<String> {
            let world = self.0.borrow();
            (!world.hand_unknown).then(|| world.held.to_string())
        }
        fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
            Some(vec![(Some(10.0), "Equipment Bag".into()), (Some(0.0), "Noiseform".into())])
        }
        fn rod_in_hand(&mut self) -> Option<bool> {
            let world = self.0.borrow();
            (!world.hand_unknown).then_some(world.held == "Noiseform")
        }
        fn equipment_open(&mut self) -> bool {
            self.0.borrow().open
        }
        fn rod_list(&mut self) -> Option<Rect> {
            self.0.borrow().open.then_some(LIST)
        }
        fn rod_card(&mut self, rod: &str) -> Option<RodCard> {
            let mut world = self.0.borrow_mut();
            if world.open && world.late_cards > 0 {
                world.late_cards -= 1;
                return None;
            }
            let index = world.rods.iter().position(|name| name.eq_ignore_ascii_case(rod)).filter(|&index| world.built(index))?;
            let equipped = world.equipped.eq_ignore_ascii_case(rod);
            world.open.then(|| RodCard { button: world.button(index), equipped, clickable: !equipped && !world.wrong_label })
        }
        fn rod_names(&mut self) -> Vec<String> {
            let world = self.0.borrow();
            if !world.open {
                return Vec::new();
            }
            (0..world.rods.len()).filter(|&index| world.built(index)).map(|index| world.rods[index].to_string()).collect()
        }
        fn rod_search_box(&mut self) -> Option<Rect> {
            let world = self.0.borrow();
            (world.has_search && world.open).then_some(SEARCH)
        }
        fn rod_search_text(&mut self) -> Option<String> {
            let world = self.0.borrow();
            world.has_search.then(|| world.search_text.clone())
        }
        fn rod_search_focused(&mut self) -> Option<bool> {
            let world = self.0.borrow();
            world.has_search.then_some(world.search_focused && world.open)
        }
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((1920.0, 1080.0))
        }
    }

    impl GameWindow for Shared {
        fn is_foreground(&self) -> bool {
            self.0.borrow().foreground
        }
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: 1920, h: 1080 })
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
            if world.down {
                world.down = false;
                world.click();
            }
            Ok(())
        }
        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.keys.push(key);
            if world.search_focused && world.open {
                // Keys go into the focused search box, not to the game.
                if key == Key::Enter {
                    world.search_focused = false;
                } else if key == Key::Backspace {
                    world.search_text.pop();
                } else if let Some(digit) = (1..=9).find(|&n| Key::digit(n) == Some(key)) {
                    world.search_text.push_str(&digit.to_string());
                }
                return Ok(());
            }
            match key {
                // The bag is in the second slot from the left.
                Key::Digit2 => {
                    world.held = "Equipment Bag";
                    world.open = true;
                }
                Key::Digit1 => {
                    world.held = "Noiseform";
                    world.open = world.window_sticks && world.open;
                }
                _ => {}
            }
            Ok(())
        }
        fn type_text(&mut self, text: &str) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            if world.search_focused && world.open {
                world.search_text.push_str(text);
            }
            Ok(())
        }
        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.cursor = Some(to);
            world.moves += 1;
            match world.upset_at_move {
                Some((at, Some(shift))) if at == world.moves => world.scroll += shift,
                Some((at, None)) if at == world.moves => world.wrong_label = true,
                _ => {}
            }
            Ok(())
        }
    }

    impl WheelSink for Shared {
        fn scroll_notch_up(&mut self) -> Result<(), InputError> {
            self.0.borrow_mut().notch(false);
            Ok(())
        }
        fn scroll_notch_down(&mut self) -> Result<(), InputError> {
            self.0.borrow_mut().notch(true);
            Ok(())
        }
    }

    /// The outcome, the world after the run, and whether the run left the bag's window open.
    fn run(world: World, rod: &str) -> (Outcome, World, bool) {
        let shared = Shared(Rc::new(RefCell::new(world)));
        let (mut game, window, mut input, mut wheel) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new(rod, Some("Noiseform"));
        let start = Instant::now();
        let mut now = start;
        for _ in 0..10_000 {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input, wheel: &mut wheel };
            if let Progress::Done(outcome) = task.update(now, &mut ports) {
                return (outcome, shared.0.replace(World::new(&[], "")), task.left_open());
            }
            now += TICK;
        }
        panic!("the run never ended");
    }

    const RODS: [&str; 5] = ["Noiseform", "Trident Rod", "Rod of the Depths", "Kraken Rod", "Celestial Rod"];

    #[test]
    fn a_shown_card_is_equipped_and_the_rod_key_takes_the_rod_back() {
        let (outcome, world, _) = run(World::new(&RODS, "Noiseform"), "Trident Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Trident Rod".into() });
        assert_eq!(world.equipped, "Trident Rod");
        assert_eq!(world.clicks, ["Trident Rod"], "one click, on the wanted card's button");
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1], "the bag's key, then the rod's");
        assert!(!world.open && world.held == "Noiseform");
        assert_eq!(world.notches, 0);
    }

    #[test]
    fn a_card_cut_off_on_the_right_is_scrolled_into_view_before_the_click() {
        let (outcome, world, _) = run(World::new(&RODS, "Noiseform"), "Celestial Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Celestial Rod".into() });
        assert!(world.notches > 0);
        assert_eq!(world.clicks, ["Celestial Rod"]);
    }

    const NINE: [&str; 9] = ["Castbound", "Celestial Rod", "Kings Rod", "Noiseform", "Onirifalx", "Pinion's Aria", "Seraphic Rod", "Tryhard Rod", "Wind Elemental"];

    #[test]
    fn a_rod_whose_card_is_not_built_yet_is_found_by_typing_its_name() {
        for (rod, start_at_end, typed) in [("Castbound", true, "castbound"), ("Wind Elemental", false, "wind elemental"), ("Pinion's Aria", false, "pinion")] {
            let mut world = World::new(&NINE, "Seraphic Rod");
            world.built_near_view = true;
            world.has_search = true;
            if start_at_end {
                world.scroll = NINE.len() as f32 * CARD_W - LIST.w;
            }
            let index = NINE.iter().position(|name| *name == rod).unwrap();
            assert!(!world.built(index), "{rod} should start unbuilt");
            let (outcome, world, _) = run(world, rod);
            assert_eq!(outcome, Outcome::Swapped { rod: rod.into() }, "{rod}");
            assert_eq!(world.equipped, rod);
            assert_eq!(world.search_text, typed, "the name went into the search box");
            assert_eq!(world.notches, 0, "no scrolling");
            assert_eq!(world.keys.last(), Some(&Key::Digit1), "the rod's key took the rod back");
            assert!(!world.open && world.held == "Noiseform");
        }
    }

    #[test]
    fn a_rod_already_in_the_hand_is_not_swapped_and_the_bag_stays_shut() {
        let mut world = World::new(&RODS, "Trident Rod");
        world.held = "Noiseform";
        let (outcome, world, _) = run(world, "noiseform");
        assert_eq!(outcome, Outcome::AlreadyEquipped { rod: "noiseform".into() });
        assert!(world.keys.is_empty() && world.clicks.is_empty() && !world.open);
        assert!(names_rod("Abyssal Noiseform", "Noiseform") && !names_rod("Noiseform Rod", "Noiseform") && !names_rod("Equipment Bag", "Noiseform"));
    }

    #[test]
    fn a_rod_found_already_equipped_by_the_search_comes_back_to_the_hand() {
        let mut world = World::new(&NINE, "Castbound");
        world.built_near_view = true;
        world.has_search = true;
        let (outcome, world, _) = run(world, "Castbound");
        assert_eq!(outcome, Outcome::AlreadyEquipped { rod: "Castbound".into() });
        assert!(!world.open, "the bag is closed: {:?}", world.keys);
    }

    #[test]
    fn an_old_search_is_emptied_before_the_name_is_typed() {
        let mut world = World::new(&NINE, "Seraphic Rod");
        world.built_near_view = true;
        world.has_search = true;
        world.search_text = "noise".into();
        let (outcome, world, _) = run(world, "Castbound");
        assert_eq!(outcome, Outcome::Swapped { rod: "Castbound".into() });
        assert_eq!(world.search_text, "castbound");
    }

    #[test]
    fn without_a_search_box_an_unbuilt_card_fails_without_a_click() {
        let mut world = World::new(&NINE, "Seraphic Rod");
        world.built_near_view = true;
        world.scroll = NINE.len() as f32 * CARD_W - LIST.w;
        let (outcome, world, _) = run(world, "Castbound");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("no card named")), "{outcome:?}");
        assert!(world.clicks.is_empty());
    }

    #[test]
    fn a_wheel_that_scrolls_the_other_way_is_turned_around() {
        let mut world = World::new(&RODS, "Noiseform");
        world.wheel_flipped = true;
        let (outcome, world, _) = run(world, "Celestial Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Celestial Rod".into() });
        assert_eq!(world.clicks, ["Celestial Rod"]);
    }

    #[test]
    fn a_card_that_never_comes_into_view_is_never_clicked() {
        let mut world = World::new(&RODS, "Noiseform");
        world.stuck_row = true;
        let (outcome, world, _) = run(world, "Celestial Rod");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("notches")), "{outcome:?}");
        assert_eq!(world.notches, MAX_NOTCHES);
        assert!(world.clicks.is_empty(), "a button cut off by the row is not clicked");
        assert_eq!(world.keys.last(), Some(&Key::Digit1), "the clean-up takes the rod back");
        assert!(!world.down);
    }

    #[test]
    fn an_equipped_rod_is_left_alone() {
        let (outcome, world, _) = run(World::new(&RODS, "Trident Rod"), "Trident Rod");
        assert_eq!(outcome, Outcome::AlreadyEquipped { rod: "Trident Rod".into() });
        assert!(world.clicks.is_empty());
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1]);
    }

    #[test]
    fn a_rod_with_no_card_fails_without_a_click() {
        let (outcome, world, _) = run(World::new(&RODS, "Noiseform"), "Missing Rod");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("no card named Missing Rod")), "{outcome:?}");
        assert!(world.clicks.is_empty());
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1]);
    }

    #[test]
    fn a_click_that_equips_nothing_ends_the_run_and_the_rod_comes_back() {
        let mut world = World::new(&RODS, "Noiseform");
        world.dead_buttons = true;
        let (outcome, world, _) = run(world, "Trident Rod");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("did not say [Equipped]")), "{outcome:?}");
        assert_eq!(world.clicks.len(), 1, "the button is clicked once only");
        assert_eq!(world.keys.last(), Some(&Key::Digit1));
        assert!(!world.down, "the mouse is up");
    }

    #[test]
    fn a_bag_that_never_opens_ends_the_run_within_its_wait() {
        struct Shut(Shared);
        impl RodSwapGame for Shut {
            fn held_tool(&mut self) -> Option<String> {
                Some("Noiseform".into())
            }
            fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
                self.0.hotbar()
            }
            fn rod_in_hand(&mut self) -> Option<bool> {
                Some(true)
            }
            fn equipment_open(&mut self) -> bool {
                false
            }
            fn rod_list(&mut self) -> Option<Rect> {
                None
            }
            fn rod_card(&mut self, _: &str) -> Option<RodCard> {
                None
            }
            fn viewport(&mut self) -> Option<(f32, f32)> {
                None
            }
        }
        let shared = Shared(Rc::new(RefCell::new(World::new(&RODS, "Noiseform"))));
        let mut game = Shut(shared.clone());
        let (window, mut input, mut wheel) = (shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new("Trident Rod", None);
        let start = Instant::now();
        let mut now = start;
        let outcome = loop {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input, wheel: &mut wheel };
            if let Progress::Done(outcome) = task.update(now, &mut ports) {
                break outcome;
            }
            now += TICK;
            assert!(now - start < RUN_CAP, "the run must end before its cap");
        };
        assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
        let world = shared.0.borrow();
        assert_eq!(world.keys, [Key::Digit2, Key::Digit2, Key::Digit2], "the bag's key a few times, and no rod key with the rod in hand");
    }

    #[test]
    fn the_run_stops_at_its_cap_and_cleans_up() {
        let shared = Shared(Rc::new(RefCell::new(World::new(&RODS, "Noiseform"))));
        let (mut game, window, mut input, mut wheel) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new("Trident Rod", None);
        let start = Instant::now();
        let mut ports = Ports { game: &mut game, window: &window, input: &mut input, wheel: &mut wheel };
        assert_eq!(task.update(start, &mut ports), Progress::Running, "the bag's key goes");
        shared.0.borrow_mut().down = true;
        task.click = Some(Click::Down { until: start + RUN_CAP * 2 });
        let outcome = task.update(start + RUN_CAP, &mut ports);
        assert!(matches!(outcome, Progress::Done(Outcome::Failed { ref reason }) if reason.contains("too long")), "{outcome:?}");
        let world = shared.0.borrow();
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1], "the clean-up presses the rod's key");
        assert!(!world.down, "the clean-up lets the button go");
    }

    #[test]
    fn roblox_leaving_the_front_stops_the_run_without_a_click() {
        let shared = Shared(Rc::new(RefCell::new(World::new(&RODS, "Noiseform"))));
        shared.0.borrow_mut().foreground = false;
        let (mut game, window, mut input, mut wheel) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new("Trident Rod", None);
        let mut ports = Ports { game: &mut game, window: &window, input: &mut input, wheel: &mut wheel };
        let outcome = task.update(Instant::now(), &mut ports);
        assert!(matches!(outcome, Progress::Done(Outcome::Failed { .. })));
        let world = shared.0.borrow();
        assert!(world.keys.is_empty() && world.clicks.is_empty(), "nothing is sent to a window that is not in front");
    }

    #[test]
    fn only_a_button_wholly_inside_the_row_and_the_window_is_clickable() {
        let client = ClientRect { x: 0, y: 0, w: 1920, h: 1080 };
        let viewport = (1920.0, 1080.0);
        let inside = Rect { x: 500.0, y: 800.0, w: 200.0, h: 40.0 };
        assert_eq!(horizontal_need(inside, LIST), 0.0);
        assert!(clickable_point(inside, client, viewport).is_some());
        let cut_right = Rect { x: 1300.0, ..inside };
        assert!(horizontal_need(cut_right, LIST) < 0.0, "it has to move left");
        let cut_left = Rect { x: 400.0, ..inside };
        assert!(horizontal_need(cut_left, LIST) > 0.0, "it has to move right");
        let off_screen = Rect { x: 1800.0, ..inside };
        assert!(clickable_point(off_screen, client, viewport).is_none());
    }

    #[test]
    fn the_bag_slot_counts_from_the_left() {
        let slots = vec![(Some(300.0), "Equipment Bag".to_string()), (Some(0.0), "Noiseform".into()), (None, "Sundial Totem".into())];
        assert_eq!(bag_slot(&slots), Some(2));
        assert_eq!(bag_slot(&[(Some(0.0), "Noiseform".to_string())]), None);
    }

    fn world(cycle: &str, weather: &str, event: &str) -> WorldState {
        WorldState { cycle: cycle.into(), weather: weather.into(), event: event.into(), admin_event: NOTHING.into(), ..WorldState::default() }
    }

    fn rule(rod: &str) -> RodRule {
        RodRule { rod: rod.into(), ..RodRule::default() }
    }

    #[test]
    fn rules_hold_by_time_weather_and_event() {
        let night = RodRule { time: TimeOfDay::Night, ..rule("A") };
        assert!(holds(&night, Some(&world("Night", "Clear", NOTHING))));
        assert!(!holds(&night, Some(&world("Day", "Clear", NOTHING))));
        assert!(!holds(&night, None), "an unread world holds a timed rule back");
        let rain = RodRule { weather: "Rain".into(), ..rule("A") };
        assert!(holds(&rain, Some(&world("Day", "rain", NOTHING))));
        assert!(!holds(&rain, Some(&world("Day", "Clear", NOTHING))));
        let event = RodRule { event_only: true, ..rule("A") };
        assert!(holds(&event, Some(&world("Day", "Clear", "Shiny Surge"))));
        assert!(!holds(&event, Some(&world("Day", "Clear", NOTHING))));
        assert!(!holds(&event, Some(&world("Day", "Clear", ""))));
        let admin = WorldState { admin_event: "Admin Abuse".into(), ..world("Day", "Clear", NOTHING) };
        assert!(holds(&event, Some(&admin)));
        assert!(holds(&rule("A"), None), "a rule with no conditions always holds");
    }

    #[test]
    fn the_first_rule_that_holds_names_the_rod() {
        let rules = [RodRule { time: TimeOfDay::Night, ..rule("Night Rod") }, rule("Day Rod"), rule("Never")];
        let mut picker = Picker::default();
        let now = Instant::now();
        let rod = |picker: &mut Picker, world: Option<&WorldState>, blocked: &[String]| picker.wanted(&rules, world, now, blocked).map(|pick| (pick.rod, pick.rule));
        assert_eq!(rod(&mut picker, Some(&world("Night", "Clear", NOTHING)), &[]), Some(("Night Rod".into(), 0)));
        assert_eq!(rod(&mut picker, Some(&world("Day", "Clear", NOTHING)), &[]), Some(("Day Rod".into(), 1)));
        assert_eq!(rod(&mut picker, Some(&world("Night", "Clear", NOTHING)), &["night rod".into()]), Some(("Day Rod".into(), 1)), "a blocked rod's rule is skipped");
        let none = [RodRule { event_only: true, ..rule("Event Rod") }];
        assert_eq!(picker.wanted(&none, Some(&world("Day", "Clear", NOTHING)), now, &[]), None, "no rule holds: nothing is wanted");
        assert_eq!(picker.wanted(&[rule("  ")], None, now, &[]), None, "a rule with no rod is skipped");
    }

    #[test]
    fn rods_with_an_every_time_take_turns_each_for_its_minutes_from_when_it_is_equipped() {
        let rules = [RodRule { every_min: 10, ..rule("A") }, RodRule { every_min: 5, ..rule("B") }, rule("C")];
        let mut picker = Picker::default();
        let t0 = Instant::now();
        let min = |m: u64| t0 + Duration::from_secs(m * 60);
        let want = |picker: &mut Picker, rules: &[RodRule], world: Option<&WorldState>, at: Instant| picker.wanted(rules, world, at, &[]).map(|pick| pick.rod);
        assert_eq!(want(&mut picker, &rules, None, t0).as_deref(), Some("A"));
        assert_eq!(want(&mut picker, &rules, None, min(30)).as_deref(), Some("A"), "A's time has not started: it is not equipped yet");
        picker.confirm("a", min(30));
        assert_eq!(want(&mut picker, &rules, None, min(39)).as_deref(), Some("A"));
        assert_eq!(want(&mut picker, &rules, None, min(40)).as_deref(), Some("B"), "A had its 10 minutes");
        picker.confirm("B", min(41));
        assert_eq!(want(&mut picker, &rules, None, min(45)).as_deref(), Some("B"));
        assert_eq!(want(&mut picker, &rules, None, min(46)).as_deref(), Some("A"), "B had its 5 minutes, back to A");
        picker.confirm("A", min(46));
        // A rule that stops holding drops out of the turns.
        let only_b = [RodRule { time: TimeOfDay::Night, every_min: 10, ..rule("A") }, RodRule { every_min: 5, ..rule("B") }];
        assert_eq!(want(&mut picker, &only_b, Some(&world("Day", "Clear", NOTHING)), min(47)).as_deref(), Some("B"));
        // A first rule with no every time wins and the turns end.
        let fixed = [rule("C"), RodRule { every_min: 5, ..rule("B") }];
        assert_eq!(want(&mut picker, &fixed, None, min(48)).as_deref(), Some("C"));
    }

    #[test]
    fn a_button_that_moves_while_the_cursor_rests_on_it_is_read_again_before_the_click() {
        let mut world = World::new(&RODS, "Noiseform");
        // The aim is move 1, the nudge move 2: the row scrolls between them.
        world.upset_at_move = Some((2, Some(100.0)));
        let (outcome, world, _) = run(world, "Trident Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Trident Rod".into() });
        assert_eq!(world.clicks, ["Trident Rod"], "the click went to the button where it is now");
        assert!(world.moves >= 4, "the button was aimed at again");
    }

    #[test]
    fn a_button_whose_label_changes_while_aiming_is_never_clicked() {
        let mut world = World::new(&RODS, "Noiseform");
        world.upset_at_move = Some((2, None));
        let (outcome, world, _) = run(world, "Trident Rod");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("does not say [Equip]")), "{outcome:?}");
        assert!(world.clicks.is_empty() && !world.down);
    }

    #[test]
    fn a_button_that_does_not_say_equip_is_never_clicked() {
        let mut world = World::new(&RODS, "Noiseform");
        world.wrong_label = true;
        let (outcome, world, _) = run(world, "Trident Rod");
        assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
        assert!(world.clicks.is_empty());
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1], "the rod comes back");
    }

    #[test]
    fn an_unread_hand_gets_no_key_at_all() {
        let mut world = World::new(&RODS, "Noiseform");
        world.hand_unknown = true;
        let (outcome, world, _) = run(world, "Trident Rod");
        assert!(matches!(outcome, Outcome::Failed { ref reason } if reason.contains("hand cannot be read")), "{outcome:?}");
        assert!(world.keys.is_empty(), "the bag's key toggles and the rod's key could put the rod away");
    }

    #[test]
    fn cards_that_show_a_moment_after_the_window_are_waited_for() {
        let mut world = World::new(&RODS, "Noiseform");
        world.late_cards = 60;
        let (outcome, _, _) = run(world, "Trident Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Trident Rod".into() });
    }

    #[test]
    fn a_window_that_stays_open_with_the_rod_in_hand_is_still_a_swap() {
        let mut world = World::new(&RODS, "Noiseform");
        world.window_sticks = true;
        let (outcome, world, left_open) = run(world, "Trident Rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "Trident Rod".into() });
        assert!(left_open);
        assert_eq!(world.keys, [Key::Digit2, Key::Digit1], "no second rod key, which would put the rod away");
    }

    #[test]
    fn card_names_match_whatever_the_letter_case() {
        let (outcome, world, _) = run(World::new(&RODS, "Noiseform"), "trident rod");
        assert_eq!(outcome, Outcome::Swapped { rod: "trident rod".into() });
        assert_eq!(world.equipped, "Trident Rod");
    }

    #[test]
    fn the_rod_key_is_the_slot_that_shows_the_rod() {
        let slots = vec![(Some(300.0), "Equipment Bag".to_string()), (Some(100.0), "Sundial Totem".into()), (Some(0.0), "Lucky Trident Rod".into())];
        assert_eq!(rod_slot(&slots, &["Trident Rod"]), Some(1));
        assert_eq!(rod_slot(&slots, &["Kraken Rod", "trident rod"]), Some(1), "the rod before is the fallback");
        assert_eq!(rod_slot(&slots, &["Kraken Rod"]), None);
    }
}
