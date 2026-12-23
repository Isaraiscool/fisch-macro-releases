// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto rod recharge: refills a rod's Power (Noiseform and the like) with plain Enchant Relics, 5 % each, once
//! it drops below the player's level. Needs the Enchant Anywhere gamepass, which puts Enchant Rod in the inventory.
//!
//! One refill is the game's own clicks: G opens the inventory, a plain "Enchant Relic" tile is clicked so the
//! relic is in the hand, then Enchant Rod and Confirm on "Enchant your Rod? (Must be holding a Relic)", and
//! [Enchant Fishing Rod] on "The Keepers Await" when the game asks. The inventory stays open, so the next relic
//! goes at once. When the Power is back at the level, G closes the inventory and the rod's hotbar key (1) takes
//! the rod back.
//!
//! The inventory draws only its first few dozen stacks, so when no relic tile shows, "enchant relic" is typed
//! into its search box (only once memory shows the box has the focus) and the tiles are read again. The box is
//! emptied before the inventory closes, then closed with its X, because G would be typed into the box.
//! When the search cannot be used or shows no plain relic, the wheel scrolls the grid down a few notches at a
//! time and the tiles are read after each scroll, until a relic shows or the list stops moving.
//!
//! Only tiles named exactly "Enchant Relic" are clicked: a mutated relic is worth far more and is never used.
//! Every click is on a button or tile found in memory and only while its window shows.

use std::time::{Duration, Instant};

use crate::coords::{self, ScreenPoint};
use crate::enchant::EnchantGame;
use crate::input::{InputError, InputSink, Key};
use crate::instance::Rect;
use crate::aquarium::WheelSink;
use crate::invsearch::{self, Search, SearchGame};
use crate::window::GameWindow;

/// The only relic a refill uses.
pub const RELIC_NAME: &str = "Enchant Relic";
/// How long a click or key may take to show its window before it is sent again.
const SHOW_WAIT: Duration = Duration::from_millis(1500);
/// Confirm and [Enchant Fishing Rod] spend a relic, so they are sent again only after this long.
const SPEND_CLICK_WAIT: Duration = Duration::from_secs(4);
/// How long the Power may take to go up after the last click.
const POWER_WAIT: Duration = Duration::from_secs(6);
/// The rest between two relics, so the game's banner and the windows settle.
const BETWEEN_RELICS: Duration = Duration::from_millis(800);
/// The altar recharges after a use: a relic that did not raise the Power is tried again after this long.
const ALTAR_WAIT: Duration = Duration::from_secs(3);
/// How often one relic is tried again on a recharging altar before the run gives up.
const ALTAR_TRIES: u32 = 5;
/// How often one click or key is sent before the run gives up.
const TRIES: u32 = 3;
/// The most relics one run uses: 20 refill an empty rod.
const MAX_RELICS: u32 = 20;
/// The most time a whole run may take.
pub const RUN_CAP: Duration = Duration::from_secs(150);
/// What a run over that time may still take to put the relic away and close the inventory.
const CLOSE_CAP: Duration = Duration::from_secs(30);
/// The cursor rests on a target this long before the click, so Roblox sees it hover.
const HOVER: Duration = Duration::from_millis(200);
const CLICK_HOLD: Duration = Duration::from_millis(60);
/// How far the cursor may be from the target when the button goes down, in pixels.
const CURSOR_SLACK: i32 = 3;
/// How long an open inventory may take to fill its grid before the run goes on without it.
const FILL_WAIT: Duration = Duration::from_millis(2500);
/// Every step waits this long after the one before it, so the game has drawn what the last one did.
const STEP_GAP: Duration = Duration::from_millis(100);
/// How long the grid gets to draw after a scroll before its tiles are read.
const SCROLL_WAIT: Duration = Duration::from_millis(350);
/// Wheel notches per scroll.
const SCROLL_NOTCHES: u32 = 3;
/// The most scrolls one run makes.
const MAX_SCROLLS: u32 = 80;
/// Scrolls in a row that change nothing: the end of the list.
const STILL_SCROLLS: u32 = 3;

/// The game as a recharge run sees it, on top of what an enchant run sees.
pub trait RechargeGame: EnchantGame + SearchGame {
    /// The Power of the rod, 0 to 100, from the hotbar's "25% Power". None when it does not show.
    fn rod_power(&mut self) -> Option<f32>;
    /// The first tile named exactly `RELIC_NAME` that shows in the inventory window.
    fn relic_tile(&mut self) -> Option<Rect>;
    /// The inventory's grid of tiles while the inventory is open; the wheel scrolls it while the cursor is on it.
    fn inventory_grid(&mut self) -> Option<Rect>;
    /// How far the inventory's scroll bar is down and how far it can go, in pixels. None when it cannot be read;
    /// the run then stops scrolling once the tiles stop changing.
    fn inventory_scroll(&mut self) -> Option<(f32, f32)> {
        None
    }
    /// The okay of the inventory's "The Altar is still recharging..." box. The hand keeps the relic, and keys
    /// (1 included) do nothing until it is pressed. None while the box does not show.
    fn altar_busy_okay(&mut self) -> Option<Rect> {
        None
    }
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn RechargeGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
    pub wheel: &'a mut dyn WheelSink,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The Power is back at the level.
    Full { power: f32, relics: u32 },
    /// No plain Enchant Relic showed in the inventory.
    OutOfRelics { power: f32, relics: u32 },
    Failed { reason: String, relics: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Running,
    Done(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// G, until the inventory shows.
    Open,
    /// The open inventory fills its grid.
    Fill { since: Instant },
    /// The relic tile, until the hand holds a relic.
    Take,
    /// No relic tile showed: "enchant relic" goes into the search box (`search` drives it).
    Search,
    /// No relic tile showed after the search: the wheel scrolls the grid down and the tiles are read again.
    Scroll { still: u32 },
    /// Enchant Rod, until "Enchant your Rod?" shows.
    Enchant,
    /// Confirm, until "The Keepers Await" shows or the question is gone.
    Confirm,
    /// [Enchant Fishing Rod], until the prompt is gone.
    Keepers,
    /// The relic is spent; the Power goes up from `before`.
    Wait { since: Instant, before: f32 },
    /// "The Altar is still recharging...": its okay, until the box is gone; the relic is used again after a rest.
    AltarOkay,
    Rest { until: Instant },
    /// G, until the inventory is closed.
    Close,
    /// The search box is emptied before the inventory closes.
    ClearSearch,
    /// The inventory's X, until it is closed: G would go into the search box.
    CloseX,
    /// The rod's key, until the hand holds the rod.
    Equip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Hover { at: ScreenPoint, until: Instant },
    Nudge { at: ScreenPoint, until: Instant },
    Down { until: Instant },
}

pub struct Task {
    /// The Power the run fills up to.
    level: f32,
    step: Step,
    sent_at: Option<Instant>,
    tries: u32,
    click: Option<Click>,
    relics: u32,
    power: f32,
    /// How the run ends once the rod is back in the hand.
    ending: Option<Outcome>,
    started: Option<Instant>,
    /// The search box's machine while the run uses it.
    search: Option<Search>,
    /// "enchant relic" is in the search box: a relic that does not show now is not in the inventory.
    searched: bool,
    /// The grid was scrolled to its end, or as far as a run may: a relic that does not show now is not there.
    scrolled: bool,
    /// Tries of the relic in hand on an altar that was still recharging.
    altar_tries: u32,
    /// The inventory's X was tried after G did not close it.
    x_tried: bool,
    /// Scrolls made so far.
    scrolls: u32,
    /// The tiles the grid showed before the last scroll.
    seen: Vec<String>,
    /// When the current step was first stepped, for `STEP_GAP`.
    step_at: Option<Instant>,
}

impl Task {
    /// A run that refills the rod until its Power is at least `level` percent.
    pub fn new(level: f32) -> Self {
        Self { level, step: Step::Open, sent_at: None, tries: 0, click: None, relics: 0, power: 0.0, ending: None, started: None, search: None, searched: false, scrolled: false, altar_tries: 0, x_tried: false, scrolls: 0, seen: Vec::new(), step_at: None }
    }

    pub fn relics(&self) -> u32 {
        self.relics
    }

    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let started = *self.started.get_or_insert(now);
        // A run that is over its time still puts the relic away and closes the inventory, in a time of its own.
        let cap = if self.ending.is_some() { RUN_CAP + CLOSE_CAP } else { RUN_CAP };
        let progress = if now.saturating_duration_since(started) >= cap {
            self.fail("the refill took too long")
        } else {
            match self.step(now, ports) {
                Ok(progress) => progress,
                Err(error) => self.fail(format!("Windows refused an input: {error}")),
            }
        };
        if progress != Progress::Running {
            self.release(ports.input);
        }
        progress
    }

    /// Lets the button go if a click holds it down. Safe to call at any time, more than once.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if matches!(self.click.take(), Some(Click::Down { .. })) {
            let _ = input.mouse_left_up();
        }
    }

    fn fail(&mut self, reason: impl Into<String>) -> Progress {
        let reason = reason.into();
        log::debug!("Auto recharge: failing in step {:?} after {} relics: {reason}", self.step, self.relics);
        // A run that opened the backpack or took a relic out ends through Close and Equip, so the next cast has
        // the rod in the hand; one already closing, or one whose Roblox left the front, ends here.
        let midway = !matches!(self.step, Step::Open | Step::Close | Step::ClearSearch | Step::CloseX | Step::Equip);
        if midway && self.ending.is_none() && !reason.contains("not in front") {
            return self.finish(Outcome::Failed { reason, relics: self.relics });
        }
        // G goes into a search box that has the focus while it is empty, which reads like one without: the X closes
        // the inventory then, and the rod comes back to the hand.
        if matches!(self.step, Step::Close) && !self.x_tried && !reason.contains("not in front") {
            self.x_tried = true;
            self.ending.get_or_insert(Outcome::Failed { reason, relics: self.relics });
            return self.next(Step::CloseX);
        }
        Progress::Done(self.ending.take().unwrap_or(Outcome::Failed { reason, relics: self.relics }))
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if let Some(click) = self.click {
            return self.press(now, click, ports);
        }
        if !ports.window.is_foreground() {
            return Ok(self.fail("Roblox is not in front"));
        }
        let step_at = *self.step_at.get_or_insert(now);
        if now.saturating_duration_since(step_at) < STEP_GAP {
            return Ok(Progress::Running);
        }
        // The altar's "still recharging" box can follow any use of the relic; it holds every key until its okay.
        if !matches!(self.step, Step::AltarOkay) && ports.game.altar_busy_okay().is_some() {
            log::info!("Auto recharge: the altar is still recharging; pressing its okay");
            return Ok(self.next(Step::AltarOkay));
        }
        match self.step {
            Step::AltarOkay => {
                if let Some(okay) = ports.game.altar_busy_okay() {
                    if self.due(now, SHOW_WAIT) {
                        return self.click_on(now, Some(okay), "the altar's okay", ports);
                    }
                    return Ok(Progress::Running);
                }
                self.altar_tries += 1;
                if self.altar_tries > ALTAR_TRIES || self.ending.is_some() {
                    let reason = format!("the altar was still recharging after {ALTAR_TRIES} tries");
                    let ending = self.ending.take().unwrap_or(Outcome::Failed { reason, relics: self.relics });
                    return Ok(self.finish(ending));
                }
                log::info!("Auto recharge: trying the relic again in {}s ({}/{ALTAR_TRIES})", ALTAR_WAIT.as_secs(), self.altar_tries);
                return Ok(self.next(Step::Rest { until: now + ALTAR_WAIT }));
            }
            Step::Open => {
                if ports.game.inventory_open() {
                    return Ok(self.next(Step::Fill { since: now }));
                }
                return self.key(now, Key::G, "the inventory did not open", ports);
            }
            Step::Fill { since } => {
                if !ports.game.inventory_open() {
                    return Ok(self.fail("the inventory closed again"));
                }
                // The grid fills a moment after the window shows; a relic is looked for only after that.
                if ports.game.shown_items().is_empty() && now.saturating_duration_since(since) < FILL_WAIT {
                    return Ok(Progress::Running);
                }
                let Some(power) = ports.game.rod_power() else {
                    return Ok(self.fail("the rod's Power cannot be read"));
                };
                self.power = power;
                log::debug!("Auto recharge: the inventory is open, Power {power:.1}% against the level {:.0}%", self.level);
                if power >= self.level {
                    return Ok(self.finish(Outcome::Full { power, relics: 0 }));
                }
                return Ok(self.next(if holds_relic(ports.game) { Step::Enchant } else { Step::Take }));
            }
            Step::Take => {
                if holds_relic(ports.game) {
                    return Ok(self.next(Step::Enchant));
                }
                if self.due(now, SHOW_WAIT) {
                    let tile = ports.game.relic_tile();
                    log::debug!("Auto recharge: relic tile read as {tile:?}");
                    let Some(tile) = tile else {
                        if !self.searched {
                            log::debug!("Auto recharge: no relic tile shows, searching the inventory");
                            self.search = Some(Search::new(RELIC_NAME));
                            return Ok(self.next(Step::Search));
                        }
                        if !self.scrolled {
                            log::debug!("Auto recharge: no relic tile shows, scrolling the inventory");
                            self.seen = ports.game.shown_items();
                            return Ok(self.next(Step::Scroll { still: 0 }));
                        }
                        return Ok(self.finish(Outcome::OutOfRelics { power: self.power, relics: self.relics }));
                    };
                    return self.click_on(now, Some(tile), "the Enchant Relic tile", ports);
                }
            }
            Step::Enchant => {
                if ports.game.confirm_button().is_some() {
                    return Ok(self.next(Step::Confirm));
                }
                if !holds_relic(ports.game) {
                    return Ok(self.next(Step::Take));
                }
                if self.due(now, SHOW_WAIT) {
                    let button = ports.game.enchant_button();
                    log::debug!("Auto recharge: Enchant Rod button read as {button:?}");
                    return self.click_on(now, button, "the Enchant Rod button", ports);
                }
            }
            Step::Confirm => {
                if ports.game.keepers_button().is_some() {
                    return Ok(self.next(Step::Keepers));
                }
                if self.sent_at.is_some() && ports.game.confirm_button().is_none() {
                    return Ok(self.next(Step::Wait { since: now, before: self.power }));
                }
                if self.due(now, SPEND_CLICK_WAIT) {
                    let button = ports.game.confirm_button();
                    log::debug!("Auto recharge: Confirm button read as {button:?}");
                    return self.click_on(now, button, "the Confirm button", ports);
                }
            }
            Step::Keepers => {
                let button = ports.game.keepers_button();
                log::debug!("Auto recharge: Enchant Fishing Rod button read as {button:?}");
                if button.is_none() && self.sent_at.is_some() {
                    return Ok(self.next(Step::Wait { since: now, before: self.power }));
                }
                if self.due(now, SPEND_CLICK_WAIT) {
                    return self.click_on(now, button, "the Enchant Fishing Rod button", ports);
                }
            }
            Step::Wait { since, before } => return Ok(self.wait(now, since, before, ports)),
            Step::Rest { until } => {
                if now >= until {
                    return Ok(self.next(if holds_relic(ports.game) { Step::Enchant } else { Step::Take }));
                }
            }
            Step::Search => match self.drive_search(now, ports)? {
                None => {}
                Some(invsearch::Action::Found(shown)) => {
                    let mut names = shown.clone();
                    names.sort();
                    names.dedup();
                    names.truncate(12);
                    log::info!("Auto recharge: the search shows {} tiles: {names:?}", shown.len());
                    self.searched = true;
                    return Ok(self.next(Step::Take));
                }
                Some(invsearch::Action::Failed(reason)) => {
                    log::info!("Auto recharge: inventory search: {reason}; scrolling the inventory instead");
                    self.searched = true;
                    self.seen = ports.game.shown_items();
                    return Ok(self.next(Step::Scroll { still: 0 }));
                }
                Some(other) => return Ok(self.fail(format!("inventory search ended with {other:?}"))),
            },
            Step::Scroll { still } => return self.scroll(now, still, ports),
            Step::Close => {
                if !ports.game.inventory_open() {
                    return Ok(self.next(Step::Equip));
                }
                if self.sent_at.is_none() && ports.game.search_text().is_some_and(|text| !text.is_empty()) {
                    self.search = Some(Search::clear());
                    return Ok(self.next(Step::ClearSearch));
                }
                if ports.game.search_focused() == Some(true) {
                    // G would go into the box.
                    return Ok(self.next(Step::CloseX));
                }
                return self.key(now, Key::G, "the inventory did not close", ports);
            }
            Step::ClearSearch => {
                if let Some(done) = self.drive_search(now, ports)? {
                    if let invsearch::Action::Failed(reason) = done {
                        log::info!("Auto recharge: the search box was not emptied: {reason}");
                    }
                    return Ok(self.next(Step::CloseX));
                }
            }
            Step::CloseX => {
                if !ports.game.inventory_open() {
                    return Ok(self.next(Step::Equip));
                }
                if self.due(now, SHOW_WAIT) {
                    let button = ports.game.close_button();
                    return self.click_on(now, button, "the inventory's X", ports);
                }
            }
            Step::Equip => {
                if holds_rod(ports.game) {
                    let ending = self.ending.take().unwrap_or(Outcome::Full { power: self.power, relics: self.relics });
                    return Ok(Progress::Done(ending));
                }
                return self.key(now, Key::Digit1, "the rod did not come back to the hand", ports);
            }
        }
        Ok(Progress::Running)
    }

    /// Waits for the Power to go up after a relic, then refills again or ends.
    fn wait(&mut self, now: Instant, since: Instant, before: f32, ports: &mut Ports) -> Progress {
        if ports.game.keepers_button().is_some() {
            return self.next(Step::Keepers);
        }
        let power = ports.game.rod_power();
        log::debug!("Auto recharge: waiting for the Power to pass {before:.1}%, read {power:?}");
        if !power.is_some_and(|power| power > before) {
            if now.saturating_duration_since(since) >= POWER_WAIT {
                if self.altar_tries < ALTAR_TRIES {
                    // The altar may still be recharging from the last relic: the same relic is used again later.
                    self.altar_tries += 1;
                    log::info!("Auto recharge: the Power did not go up; the altar may be recharging, trying again in {}s ({}/{ALTAR_TRIES})", ALTAR_WAIT.as_secs(), self.altar_tries);
                    return self.next(Step::Rest { until: now + ALTAR_WAIT });
                }
                // Through Close and Equip, so the backpack shuts and the rod is back in the hand for the next cast.
                return self.finish(Outcome::Failed { reason: "the Power did not go up after the relic".into(), relics: self.relics });
            }
            return Progress::Running;
        }
        let power = power.unwrap_or(before);
        self.altar_tries = 0;
        self.relics += 1;
        self.power = power;
        log::info!("Auto recharge: relic {} brought the Power to {power:.0}%", self.relics);
        if power >= self.level {
            return self.finish(Outcome::Full { power, relics: self.relics });
        }
        if self.relics >= MAX_RELICS {
            return self.finish(Outcome::Failed { reason: format!("{MAX_RELICS} relics did not bring the Power to {:.0}%", self.level), relics: self.relics });
        }
        self.next(Step::Rest { until: now + BETWEEN_RELICS })
    }

    /// Does what the search box's machine asks. Returns its result once it has one.
    fn drive_search(&mut self, now: Instant, ports: &mut Ports) -> Result<Option<invsearch::Action>, InputError> {
        let Some(search) = self.search.as_mut() else {
            return Ok(Some(invsearch::Action::Failed("no search is running".into())));
        };
        match search.step(now, &mut *ports.game) {
            invsearch::Action::Wait => {}
            invsearch::Action::Click(_, (x, y)) => {
                // A small target at the point the search wants clicked: near the box's right end.
                let target = Rect { x: x - 1.0, y: y - 1.0, w: 2.0, h: 2.0 };
                self.tries = 0;
                if let Progress::Done(Outcome::Failed { reason, .. }) = self.click_on(now, Some(target), "the search box", ports)? {
                    self.search = None;
                    return Ok(Some(invsearch::Action::Failed(reason)));
                }
            }
            invsearch::Action::Key(key) => ports.input.tap_key(key)?,
            invsearch::Action::SelectAll => ports.input.select_all()?,
            invsearch::Action::Type(text) => {
                log::debug!("Auto recharge: typing {text:?} into the search box");
                ports.input.type_text(&text)?;
            }
            done => {
                self.search = None;
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// Closes the inventory and takes the rod back before the run ends with `ending`.
    fn finish(&mut self, ending: Outcome) -> Progress {
        self.ending = Some(ending);
        self.next(Step::Close)
    }

    /// One scroll of the grid, once the last one had time to draw: a relic that shows goes back to `Take`.
    fn scroll(&mut self, now: Instant, still: u32, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.inventory_open() {
            return Ok(self.fail("the inventory closed while it was scrolled"));
        }
        if !self.due(now, SCROLL_WAIT) {
            return Ok(Progress::Running);
        }
        if ports.game.relic_tile().is_some() {
            log::debug!("Auto recharge: a relic tile shows after {} scrolls", self.scrolls);
            return Ok(self.next(Step::Take));
        }
        let mut still = still;
        if self.sent_at.is_some() {
            let shown = ports.game.shown_items();
            still = if shown == self.seen { still + 1 } else { 0 };
            self.seen = shown;
        }
        let bar = ports.game.inventory_scroll();
        let at_end = bar.is_some_and(|(position, max)| position >= max - 1.0);
        if self.sent_at.is_some() || at_end {
            log::debug!("Auto recharge: scroll bar {bar:?} after {} scrolls", self.scrolls);
        }
        if at_end || still >= STILL_SCROLLS || self.scrolls >= MAX_SCROLLS {
            log::info!("Auto recharge: no plain Enchant Relic after {} scrolls", self.scrolls);
            self.scrolled = true;
            return Ok(self.next(Step::Take));
        }
        let Some(at) = ports.game.inventory_grid().and_then(|grid| screen_point(grid, ports)) else {
            return Ok(self.fail("the inventory's grid is not on screen"));
        };
        self.step = Step::Scroll { still };
        self.sent_at = Some(now);
        // The wheel scrolls the grid only while the cursor is on it.
        let on_grid = ports.window.cursor().is_some_and(|cursor| (cursor.x - at.x).abs() <= CURSOR_SLACK && (cursor.y - at.y).abs() <= CURSOR_SLACK);
        if !on_grid {
            ports.input.glide_cursor(at)?;
            return Ok(Progress::Running);
        }
        for _ in 0..SCROLL_NOTCHES {
            ports.wheel.scroll_notch_down()?;
        }
        self.scrolls += 1;
        Ok(Progress::Running)
    }

    fn next(&mut self, step: Step) -> Progress {
        log::debug!("Auto recharge: step {:?} -> {step:?}", self.step);
        self.step = step;
        self.sent_at = None;
        self.tries = 0;
        self.step_at = None;
        Progress::Running
    }

    fn due(&self, now: Instant, wait: Duration) -> bool {
        self.sent_at.is_none_or(|sent| now.saturating_duration_since(sent) >= wait)
    }

    fn sent(&mut self, now: Instant) {
        self.sent_at = Some(now);
        self.tries += 1;
    }

    /// Taps `key` once its last tap had time to show, or ends the run after `TRIES` taps.
    fn key(&mut self, now: Instant, key: Key, failure: &str, ports: &mut Ports) -> Result<Progress, InputError> {
        if !self.due(now, SHOW_WAIT) {
            return Ok(Progress::Running);
        }
        if self.tries >= TRIES {
            return Ok(self.fail(failure));
        }
        log::debug!("Auto recharge: tapping {key:?} (try {} in step {:?})", self.tries + 1, self.step);
        ports.input.tap_key(key)?;
        self.sent(now);
        Ok(Progress::Running)
    }

    /// Starts a click on the middle of `target`, or ends the run when it is missing or was clicked enough.
    fn click_on(&mut self, now: Instant, target: Option<Rect>, what: &str, ports: &mut Ports) -> Result<Progress, InputError> {
        if self.tries >= TRIES {
            return Ok(self.fail(format!("{what} did nothing")));
        }
        let Some(rect) = target else {
            return Ok(self.fail(format!("{what} is not on screen")));
        };
        let Some(at) = screen_point(rect, ports) else {
            return Ok(self.fail(format!("{what} is outside the game window")));
        };
        log::debug!("Auto recharge: clicking {what} at {at:?} (try {} in step {:?})", self.tries + 1, self.step);
        ports.input.glide_cursor(at)?;
        self.click = Some(Click::Hover { at, until: now + HOVER });
        self.sent(now);
        Ok(Progress::Running)
    }

    fn press(&mut self, now: Instant, click: Click, ports: &mut Ports) -> Result<Progress, InputError> {
        self.click = match click {
            Click::Hover { at, until } if now >= until => {
                let nudged = ScreenPoint { x: at.x + 1, y: at.y };
                ports.input.move_cursor(nudged)?;
                Some(Click::Nudge { at: nudged, until: now + HOVER })
            }
            Click::Nudge { at, until } if now >= until => {
                // The button goes down only where it was aimed, with Roblox in front.
                let on_target = ports.window.cursor().is_some_and(|cursor| (cursor.x - at.x).abs() <= CURSOR_SLACK && (cursor.y - at.y).abs() <= CURSOR_SLACK);
                log::debug!("Auto recharge: button down at {at:?}, cursor on target {on_target}");
                if !ports.window.is_foreground() || !on_target {
                    self.click = None;
                    return Ok(self.fail("the mouse moved or Roblox left the front, so the click was not made"));
                }
                ports.input.mouse_left_down()?;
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

/// The middle of a GUI rectangle on the screen, when it is inside the game window.
fn screen_point(rect: Rect, ports: &mut Ports) -> Option<ScreenPoint> {
    let client = ports.window.client_rect()?;
    let viewport = ports.game.viewport()?;
    coords::gui_to_screen((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), client, viewport).filter(|&point| coords::contains(client, point))
}

/// A tile named exactly "Enchant Relic", spaces aside: never a mutated relic such as "Shiny Enchant Relic".
pub fn is_plain_relic(name: &str) -> bool {
    name.split_whitespace().collect::<Vec<_>>().join(" ").eq_ignore_ascii_case(RELIC_NAME)
}

fn holds_relic(game: &mut dyn RechargeGame) -> bool {
    game.held_tool().is_some_and(|name| name.to_lowercase().split_whitespace().any(|word| word == "relic"))
}

/// The hand holds the rod of hotbar slot 1, as its text ends: "Propensity Spirit Noiseform" holds "Noiseform".
fn holds_rod(game: &mut dyn RechargeGame) -> bool {
    let Some(held) = game.held_tool().filter(|held| !held.trim().is_empty()) else {
        return false;
    };
    let Some(mut slots) = game.hotbar() else {
        return false;
    };
    slots.sort_by(|a, b| a.0.unwrap_or(f32::MAX).total_cmp(&b.0.unwrap_or(f32::MAX)));
    let Some((_, slot)) = slots.into_iter().next() else {
        return false;
    };
    slot.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().ends_with(&held.trim().to_lowercase())
}

/// The Power in a label such as "25% Power" or "Power: 25%".
pub fn parse_power(text: &str) -> Option<f32> {
    let digits: String = text.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let power: f32 = digits.parse().ok()?;
    (text.contains('%') && (0.0..=100.0).contains(&power)).then_some(power)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::ClientRect;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TICK: Duration = Duration::from_millis(10);

    /// A small game: an inventory with relic tiles, the question, the prompt, the Power and the hand.
    struct World {
        inventory: bool,
        question: bool,
        prompt: bool,
        power: f32,
        relics: u32,
        held: &'static str,
        clicks: Vec<&'static str>,
        keys: Vec<Key>,
        cursor: Option<ScreenPoint>,
        down: bool,
        /// The relics are past the stacks the grid draws: only a search shows them.
        buried: bool,
        search: String,
        focused: bool,
        /// A click on the search box does not give it the focus.
        box_dead: bool,
        /// The focus cannot be read.
        blind: bool,
        typed: Vec<String>,
        /// How far the grid is scrolled, in notches.
        scroll: u32,
        /// The relics show without a search once the grid is scrolled this far; None: only a search shows them.
        deep: Option<u32>,
        /// The scroll bar can be read.
        bar: bool,
        /// Uses of the relic the altar answers with "The Altar is still recharging..." before it takes one.
        busy: u32,
        /// That box shows; its okay closes it.
        altar_box: bool,
    }

    impl World {
        fn new(power: f32, relics: u32) -> Self {
            World {
                inventory: false,
                question: false,
                prompt: false,
                power,
                relics,
                held: "Noiseform",
                clicks: Vec::new(),
                keys: Vec::new(),
                cursor: None,
                down: false,
                buried: false,
                search: String::new(),
                focused: false,
                box_dead: false,
                blind: false,
                typed: Vec::new(),
                scroll: 0,
                deep: None,
                bar: false,
                busy: 0,
                altar_box: false,
            }
        }

        /// The relics are far down the grid: a scroll of `notches` shows them.
        fn deep(power: f32, relics: u32, notches: u32) -> Self {
            World { buried: true, deep: Some(notches), ..World::new(power, relics) }
        }

        fn buried(power: f32, relics: u32) -> Self {
            World { buried: true, ..World::new(power, relics) }
        }

        /// The tiles the grid draws: the first stacks, or what matches the search.
        fn shown(&self) -> Vec<String> {
            if !self.inventory {
                return Vec::new();
            }
            let mut bag = vec!["Shiny Enchant Relic".to_string(), "Aurora Totem".to_string()];
            if self.relics > 0 {
                bag.push(RELIC_NAME.to_string());
            }
            if self.search.is_empty() {
                // The list ends after 24 notches: scrolling on changes nothing.
                let mut first = vec![format!("Bait Crate {}", self.scroll.min(24)), "Aurora Totem".to_string()];
                let reached = self.deep.is_some_and(|notches| self.scroll >= notches);
                if (!self.buried || reached) && self.relics > 0 {
                    first.push(RELIC_NAME.to_string());
                }
                return first;
            }
            bag.into_iter().filter(|item| item.to_lowercase().contains(&self.search)).collect()
        }

        fn target(at: ScreenPoint) -> Option<&'static str> {
            // The click lands one pixel right of the middle, after the nudge.
            match (at.x / 100, at.y / 100) {
                (1, 1) => Some("tile"),
                (2, 1) => Some("enchant"),
                (3, 1) => Some("confirm"),
                (4, 1) => Some("keepers"),
                (5, 1) => Some("search"),
                (6, 1) => Some("close"),
                (7, 1) => Some("grid"),
                (8, 1) => Some("altar okay"),
                _ => None,
            }
        }

        fn click(&mut self) {
            let Some(at) = self.cursor else { return };
            let Some(target) = Self::target(at) else { return };
            self.clicks.push(target);
            self.focused = target == "search" && self.inventory && !self.box_dead;
            match target {
                "close" => self.inventory = false,
                "tile" if self.inventory && self.relics > 0 => self.held = "Enchant Relic",
                "enchant" if self.inventory && self.held == "Enchant Relic" && self.busy > 0 => {
                    self.busy -= 1;
                    self.altar_box = true;
                }
                "altar okay" if self.altar_box => self.altar_box = false,
                "enchant" if self.inventory && self.held == "Enchant Relic" => self.question = true,
                "confirm" if self.question => {
                    self.question = false;
                    self.prompt = true;
                }
                "keepers" if self.prompt => {
                    self.prompt = false;
                    self.relics -= 1;
                    self.power = (self.power + 5.0).min(100.0);
                    if self.relics == 0 {
                        self.held = "";
                    }
                }
                _ => {}
            }
        }
    }

    #[derive(Clone)]
    struct Shared(Rc<RefCell<World>>);

    fn rect(x: f32) -> Rect {
        Rect { x, y: 100.0, w: 2.0, h: 2.0 }
    }

    impl EnchantGame for Shared {
        fn held_tool(&mut self) -> Option<String> {
            Some(self.0.borrow().held.to_string())
        }
        fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
            Some(vec![(Some(0.0), "Propensity Spirit Noiseform".into()), (Some(1.0), "Equipment Bag".into())])
        }
        fn equipped_enchants(&mut self) -> Option<Vec<String>> {
            Some(Vec::new())
        }
        fn inventory_open(&mut self) -> bool {
            self.0.borrow().inventory
        }
        fn enchant_button(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then(|| rect(200.0))
        }
        fn confirm_button(&mut self) -> Option<Rect> {
            self.0.borrow().question.then(|| rect(300.0))
        }
        fn keepers_button(&mut self) -> Option<Rect> {
            self.0.borrow().prompt.then(|| rect(400.0))
        }
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((1000.0, 1000.0))
        }
    }

    impl RechargeGame for Shared {
        fn rod_power(&mut self) -> Option<f32> {
            Some(self.0.borrow().power)
        }
        fn relic_tile(&mut self) -> Option<Rect> {
            let world = self.0.borrow();
            world.shown().iter().any(|item| is_plain_relic(item)).then(|| rect(100.0))
        }
        fn inventory_grid(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then(|| rect(700.0))
        }
        fn inventory_scroll(&mut self) -> Option<(f32, f32)> {
            let world = self.0.borrow();
            // 10 pixels a notch; the list ends at 24 notches. A blind world has no bar.
            (world.inventory && world.bar).then(|| ((world.scroll.min(24) * 10) as f32, 240.0))
        }
        fn altar_busy_okay(&mut self) -> Option<Rect> {
            self.0.borrow().altar_box.then(|| rect(800.0))
        }
    }

    impl WheelSink for Shared {
        fn scroll_notch_up(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.scroll = world.scroll.saturating_sub(1);
            Ok(())
        }
        fn scroll_notch_down(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            // The wheel scrolls the grid only while the cursor is on it.
            if world.inventory && world.cursor.and_then(World::target) == Some("grid") {
                world.scroll += 1;
            }
            Ok(())
        }
    }

    impl SearchGame for Shared {
        fn search_box(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then_some(Rect { x: 500.0, y: 100.0, w: 20.0, h: 2.0 })
        }
        fn search_text(&mut self) -> Option<String> {
            Some(self.0.borrow().search.clone())
        }
        fn search_focused(&mut self) -> Option<bool> {
            let world = self.0.borrow();
            (!world.blind).then_some(world.focused)
        }
        fn shown_items(&mut self) -> Vec<String> {
            self.0.borrow().shown()
        }
        fn close_button(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then(|| rect(600.0))
        }
    }

    impl GameWindow for Shared {
        fn is_foreground(&self) -> bool {
            true
        }
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: 1000, h: 1000 })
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
            match key {
                Key::Backspace if world.focused => {
                    world.search.pop();
                }
                Key::G if world.focused => world.search.push('g'),
                Key::G => world.inventory = !world.inventory,
                Key::Digit1 => world.held = "Noiseform",
                _ => {}
            }
            Ok(())
        }
        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            self.0.borrow_mut().cursor = Some(to);
            Ok(())
        }
        fn type_text(&mut self, text: &str) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.typed.push(text.to_string());
            if world.focused {
                world.search.push_str(text);
            }
            Ok(())
        }
    }

    fn run(world: World, level: f32) -> (Outcome, World) {
        let shared = Shared(Rc::new(RefCell::new(world)));
        let (mut game, window, mut input, mut wheel) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
        let mut task = Task::new(level);
        let mut now = Instant::now();
        for _ in 0..20_000 {
            let mut ports = Ports { game: &mut game, window: &window, input: &mut input, wheel: &mut wheel };
            if let Progress::Done(outcome) = task.update(now, &mut ports) {
                return (outcome, shared.0.replace(World::new(0.0, 0)));
            }
            now += TICK;
        }
        panic!("the run never ended");
    }

    #[test]
    fn a_low_rod_is_refilled_to_the_level_and_the_rod_is_held_again() {
        let (outcome, world) = run(World::new(30.0, 10), 50.0);
        assert_eq!(outcome, Outcome::Full { power: 50.0, relics: 4 });
        assert_eq!(world.relics, 6);
        assert!(!world.inventory, "the inventory is closed again");
        assert_eq!(world.held, "Noiseform");
        assert_eq!(world.keys.last(), Some(&Key::Digit1));
        assert_eq!(world.clicks.iter().filter(|click| **click == "tile").count(), 1, "the relic stays in the hand between refills");
    }

    #[test]
    fn a_recharging_altar_gets_its_okay_and_the_relic_is_used_again() {
        let (outcome, world) = run(World { busy: 2, ..World::new(80.0, 10) }, 85.0);
        assert_eq!(outcome, Outcome::Full { power: 85.0, relics: 1 });
        assert_eq!(world.clicks.iter().filter(|click| **click == "altar okay").count(), 2);
        assert!(!world.inventory && !world.altar_box);
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn an_altar_that_stays_busy_ends_with_the_backpack_shut_and_the_rod_in_hand() {
        let (outcome, world) = run(World { busy: 99, ..World::new(80.0, 10) }, 85.0);
        assert!(matches!(outcome, Outcome::Failed { ref reason, .. } if reason.contains("still recharging")), "{outcome:?}");
        assert_eq!(world.clicks.iter().filter(|click| **click == "altar okay").count() as u32, ALTAR_TRIES + 1);
        assert!(!world.inventory && !world.altar_box);
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn running_out_of_relics_ends_with_the_rod_back_in_hand() {
        let (outcome, world) = run(World::new(30.0, 2), 50.0);
        assert_eq!(outcome, Outcome::OutOfRelics { power: 40.0, relics: 2 });
        assert!(!world.inventory);
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn a_rod_already_at_the_level_spends_nothing() {
        let (outcome, world) = run(World::new(60.0, 5), 50.0);
        assert_eq!(outcome, Outcome::Full { power: 60.0, relics: 0 });
        assert!(world.clicks.is_empty());
        assert_eq!(world.relics, 5);
    }

    #[test]
    fn a_relic_past_the_drawn_stacks_is_found_by_a_search_and_the_box_is_emptied_after() {
        let (outcome, world) = run(World::buried(30.0, 10), 50.0);
        assert_eq!(outcome, Outcome::Full { power: 50.0, relics: 4 });
        assert_eq!(world.typed, ["enchant relic"]);
        assert_eq!(world.search, "", "the box is emptied before the inventory closes");
        assert!(!world.inventory);
        assert_eq!(world.clicks.last(), Some(&"close"), "closed with its X, not G, while the box has the focus");
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn the_name_is_typed_only_after_the_box_shows_the_focus() {
        let mut start = World::buried(30.0, 10);
        start.search = "tot".into();
        let (outcome, world) = run(start, 50.0);
        assert!(matches!(outcome, Outcome::Full { .. }));
        let first_type = world.keys.iter().position(|key| *key == Key::Backspace).expect("the old text is cleared");
        assert_eq!(world.keys[first_type..first_type + 3], [Key::Backspace; 3]);
        assert_eq!(world.typed, ["enchant relic"]);
    }

    #[test]
    fn a_box_that_never_takes_the_focus_gets_no_keys_and_the_grid_is_scrolled_instead() {
        let mut start = World::deep(30.0, 10, 9);
        start.box_dead = true;
        let (outcome, world) = run(start, 50.0);
        assert_eq!(outcome, Outcome::Full { power: 50.0, relics: 4 });
        assert!(world.typed.is_empty());
        assert!(!world.keys.contains(&Key::Backspace));
        assert!(world.scroll >= 9, "the grid was scrolled to the relics");
        assert!(!world.inventory);
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn nothing_is_typed_when_the_focus_cannot_be_read() {
        let mut start = World::deep(30.0, 10, 6);
        start.blind = true;
        let (outcome, world) = run(start, 50.0);
        assert!(matches!(outcome, Outcome::Full { .. }));
        assert!(world.typed.is_empty());
        assert!(!world.keys.contains(&Key::Backspace));
    }

    #[test]
    fn a_grid_scrolled_to_its_end_with_no_relic_ends_out_of_relics() {
        let mut start = World::deep(30.0, 10, 1000);
        start.box_dead = true;
        let (outcome, world) = run(start, 50.0);
        assert_eq!(outcome, Outcome::OutOfRelics { power: 30.0, relics: 0 });
        assert!(world.scroll >= 24 && world.scroll < 40, "it stops once the list stops moving, scrolled {}", world.scroll);
        assert!(!world.clicks.contains(&"tile"));
        assert!(!world.inventory);
        assert_eq!(world.held, "Noiseform");
    }

    #[test]
    fn the_scroll_bar_at_its_end_stops_the_scrolling_at_once() {
        let mut start = World::deep(30.0, 10, 1000);
        start.box_dead = true;
        start.bar = true;
        let (outcome, world) = run(start, 50.0);
        assert_eq!(outcome, Outcome::OutOfRelics { power: 30.0, relics: 0 });
        assert!(world.scroll >= 24 && world.scroll <= 27, "it stops at the bar's end, scrolled {}", world.scroll);
    }

    #[test]
    fn the_grid_scrolls_only_with_the_cursor_on_it_and_clicks_nothing_while_it_scrolls() {
        let mut start = World::deep(30.0, 10, 3);
        start.box_dead = true;
        let (_, world) = run(start, 50.0);
        assert!(!world.clicks.contains(&"grid"), "scrolling never clicks the grid");
    }

    #[test]
    fn no_plain_relic_after_the_search_ends_out_of_relics_for_a_later_try() {
        let (outcome, world) = run(World::buried(30.0, 0), 50.0);
        assert_eq!(outcome, Outcome::OutOfRelics { power: 30.0, relics: 0 });
        assert_eq!(world.typed, ["enchant relic"]);
        assert!(!world.clicks.contains(&"tile"), "the Shiny Enchant Relic is never clicked");
        assert!(!world.inventory);
        assert_eq!(world.search, "");
    }

    #[test]
    fn only_a_tile_named_exactly_enchant_relic_counts() {
        assert!(is_plain_relic("Enchant Relic"));
        assert!(is_plain_relic(" enchant  relic "));
        assert!(!is_plain_relic("Shiny Enchant Relic"));
        assert!(!is_plain_relic("Enchant Relic (Sparkling)"));
        assert!(!is_plain_relic("Exalted Relic"));
    }

    #[test]
    fn power_labels_are_read() {
        assert_eq!(parse_power("25% Power"), Some(25.0));
        assert_eq!(parse_power("Power: 48%"), Some(48.0));
        assert_eq!(parse_power("Power"), None);
        assert_eq!(parse_power("250% Power"), None);
    }
}
