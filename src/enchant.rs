// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto enchant: rolls the rod's enchant with the relic in hand until it is one the player wants.
//!
//! The player holds the relic and starts the run. One roll is the game's own three clicks: Enchant Rod in the
//! inventory (G opens it), Confirm on "Enchant your Rod?", then [Enchant Fishing Rod] on "The Keepers Await"
//! when the game asks that (it does not always).
//! The result is read from the hotbar: the rod's slot reads "<enchant> <affix> <rod>", such as
//! "Storming Tryhard Flimsy Rod". The run stops when that text has a wanted enchant, when the hand no longer
//! holds a relic, after the most rolls the player allows, or when anything is not as expected.
//!
//! Every click is on a button found by name in memory and only while its window shows. Nothing else is
//! clicked, and a roll never starts when the rod already has a wanted enchant.

use std::time::{Duration, Instant};

use crate::coords::{self, ScreenPoint};
use crate::input::{InputError, InputSink, Key};
use crate::instance::Rect;
use crate::window::GameWindow;

/// How long a click or key may take to show its window before it is sent again.
const SHOW_WAIT: Duration = Duration::from_millis(1500);
/// Confirm and [Enchant Fishing Rod] start a roll, so they are sent again only after this long with their
/// window still up: a slow server must not get a second click that rolls a second time.
const ROLL_CLICK_WAIT: Duration = Duration::from_secs(4);
/// The most time one roll may take, from its first click to its checked result.
const ROLL_CAP: Duration = Duration::from_secs(30);
/// How far the cursor may be from the button when the button goes down, in pixels.
const CURSOR_SLACK: i32 = 3;
/// How often one click or key is sent before the run gives up.
const TRIES: u32 = 3;
/// How long the game may take to put the new enchant on the hotbar after the last click.
const RESULT_WAIT: Duration = Duration::from_secs(6);
/// The rest between two rolls, so the result banner is gone before the next click.
const BETWEEN_ROLLS: Duration = Duration::from_millis(1500);
/// The cursor rests on a button this long before the click, so Roblox sees it hover.
const HOVER: Duration = Duration::from_millis(200);
/// How long the button stays down.
const CLICK_HOLD: Duration = Duration::from_millis(60);

/// The game as an enchant run sees it.
pub trait EnchantGame {
    /// The name of the tool in the character's hand, "" for an empty hand, None when it cannot be read.
    fn held_tool(&mut self) -> Option<String>;
    /// The hotbar's slots as (left edge, item text), None without a hotbar.
    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>>;
    /// The enchant names on the equipped rod's card in the Equipment Bag, such as ["Storming"]. Empty for a rod
    /// without one, None when the card cannot be read.
    fn equipped_enchants(&mut self) -> Option<Vec<String>>;
    /// The names of the tools the player carries, without enchants, such as "Sunken Rod".
    fn carried_tools(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The inventory window shows.
    fn inventory_open(&mut self) -> bool;
    /// The inventory's Enchant Rod button, while the inventory shows.
    fn enchant_button(&mut self) -> Option<Rect>;
    /// Confirm on "Enchant your Rod?", while that question shows.
    fn confirm_button(&mut self) -> Option<Rect>;
    /// [Enchant Fishing Rod] on "The Keepers Await", while that prompt shows and is about enchanting a rod.
    fn keepers_button(&mut self) -> Option<Rect>;
    fn viewport(&mut self) -> Option<(f32, f32)>;
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn EnchantGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
}

/// What the player asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    /// Enchant names that end the run, matched as whole words in any case. Empty means none: the run then
    /// stops only at `max_rolls` or when the relics run out.
    pub targets: Vec<String>,
    pub max_rolls: u32,
}

impl Goal {
    /// The wanted enchant among the rod's `enchants`, if any. Names match whole, in any case.
    pub fn hit(&self, enchants: &[String]) -> Option<String> {
        self.targets
            .iter()
            .map(|target| target.trim())
            .find(|target| enchants.iter().any(|enchant| enchant.trim().eq_ignore_ascii_case(target)))
            .map(str::to_string)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The rod has a wanted enchant. The rod's text is kept.
    Hit { rod: String, rolls: u32 },
    /// The hand no longer holds a relic.
    OutOfRelics { rod: String, rolls: u32 },
    MaxRolls { rod: String, rolls: u32 },
    /// The run stopped on something unexpected; what the rod has is unchanged since the last roll.
    Failed { reason: String, rolls: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Running,
    Done(Outcome),
}

/// The button a click is for, and the window that it should bring up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// G, until the inventory shows.
    Open,
    /// Enchant Rod, until "Enchant your Rod?" shows.
    Enchant,
    /// Confirm, until "The Keepers Await" shows or the question is gone.
    Confirm,
    /// [Enchant Fishing Rod], until the prompt is gone.
    Keepers,
    /// The roll is in; the hotbar text changes.
    Result { since: Instant },
    /// The hotbar changed; the rod's card shows the same enchant, which is the one checked.
    Verify { since: Instant },
    /// The rest before the next roll.
    Rest { until: Instant },
}

/// A click under way: the cursor moves, rests, nudges by one pixel, then the button goes down and up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Hover { at: ScreenPoint, until: Instant },
    Nudge { at: ScreenPoint, until: Instant },
    Down { until: Instant },
}

pub struct Task {
    goal: Goal,
    step: Step,
    /// When the current step's key or click was last sent, and how often.
    sent_at: Option<Instant>,
    tries: u32,
    click: Option<Click>,
    /// The rod's hotbar text before the roll under way.
    before: Option<String>,
    rolls: u32,
    started: bool,
    /// When the roll under way sent its first click.
    roll_started: Option<Instant>,
}

impl Task {
    pub fn new(goal: Goal) -> Self {
        Self { goal, step: Step::Open, sent_at: None, tries: 0, click: None, before: None, rolls: 0, started: false, roll_started: None }
    }

    pub fn rolls(&self) -> u32 {
        self.rolls
    }

    /// The rod's hotbar text as last read, such as "Storming Tryhard Flimsy Rod".
    pub fn rod(&self) -> Option<&str> {
        self.before.as_deref()
    }

    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let progress = match self.step(now, ports) {
            Ok(progress) => progress,
            Err(error) => self.fail(format!("Windows refused an input: {error}")),
        };
        if progress != Progress::Running {
            self.release(ports.input);
            // The inventory is closed again, so fishing started next does not click into it.
            if ports.window.is_foreground() && ports.game.inventory_open() {
                let _ = ports.input.tap_key(Key::G);
            }
        }
        progress
    }

    /// Lets the button go if a click holds it down. Safe to call at any time, more than once.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if matches!(self.click.take(), Some(Click::Down { .. })) {
            let _ = input.mouse_left_up();
        }
    }

    fn fail(&self, reason: impl Into<String>) -> Progress {
        let reason = reason.into();
        log::debug!("Auto enchant: failing in step {:?} after {} rolls: {reason}", self.step, self.rolls);
        Progress::Done(Outcome::Failed { reason, rolls: self.rolls })
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if let Some(click) = self.click {
            return self.press(now, click, ports);
        }
        if !ports.window.is_foreground() {
            return Ok(self.fail("Roblox is not in front"));
        }
        if self.roll_started.is_some_and(|start| now.saturating_duration_since(start) >= ROLL_CAP) {
            return Ok(self.fail("a roll took too long"));
        }
        if !self.started {
            self.started = true;
            return Ok(self.begin(ports));
        }
        match self.step {
            Step::Open => {
                if ports.game.inventory_open() {
                    return Ok(self.next(Step::Enchant));
                }
                if self.due(now) {
                    if self.tries >= TRIES {
                        return Ok(self.fail("the inventory did not open"));
                    }
                    log::debug!("Auto enchant: tapping G to open the inventory (try {})", self.tries + 1);
                    ports.input.tap_key(Key::G)?;
                    self.sent(now);
                }
            }
            Step::Enchant => {
                if ports.game.confirm_button().is_some() {
                    return Ok(self.next(Step::Confirm));
                }
                if self.due(now) {
                    self.roll_started.get_or_insert(now);
                    let button = ports.game.enchant_button();
                    log::debug!("Auto enchant: Enchant Rod button read as {button:?}");
                    return self.click_on(now, button, "the Enchant Rod button", ports);
                }
            }
            Step::Confirm => {
                if ports.game.keepers_button().is_some() {
                    return Ok(self.next(Step::Keepers));
                }
                // The game asks "The Keepers Await" only sometimes; without it the roll starts at Confirm.
                if self.sent_at.is_some() && ports.game.confirm_button().is_none() {
                    return Ok(self.next(Step::Result { since: now }));
                }
                if self.due_after(now, ROLL_CLICK_WAIT) {
                    let button = ports.game.confirm_button();
                    log::debug!("Auto enchant: Confirm button read as {button:?}");
                    return self.click_on(now, button, "the Confirm button", ports);
                }
            }
            Step::Keepers => {
                let button = ports.game.keepers_button();
                log::debug!("Auto enchant: Enchant Fishing Rod button read as {button:?}");
                if button.is_none() && self.sent_at.is_some() {
                    return Ok(self.next(Step::Result { since: now }));
                }
                if self.due_after(now, ROLL_CLICK_WAIT) {
                    return self.click_on(now, button, "the Enchant Fishing Rod button", ports);
                }
            }
            Step::Result { since } => return Ok(self.result(now, since, ports)),
            Step::Verify { since } => return Ok(self.verify(now, since, ports)),
            Step::Rest { until } => {
                if now >= until {
                    let next = if ports.game.inventory_open() { Step::Enchant } else { Step::Open };
                    return Ok(self.next(next));
                }
            }
        }
        Ok(Progress::Running)
    }

    /// The checks before the first roll: a relic in hand, a rod on the hotbar, and no wanted enchant yet.
    fn begin(&mut self, ports: &mut Ports) -> Progress {
        let Some(rod) = rod_text(ports.game) else {
            return self.fail("the rod's hotbar slot cannot be read");
        };
        self.before = Some(rod.clone());
        let enchants = enchants(ports.game, &rod);
        log::debug!("Auto enchant: before the first roll the rod reads {rod:?} with enchants {enchants:?}");
        let Some(enchants) = enchants else {
            return self.fail("the rod's enchant cannot be read: open the Equipment Bag once");
        };
        if self.goal.hit(&enchants).is_some() {
            return Progress::Done(Outcome::Hit { rod, rolls: 0 });
        }
        if !holds_relic(ports.game) {
            return self.fail("hold a relic first");
        }
        Progress::Running
    }

    /// Waits for the hotbar to show the new enchant, then decides whether to roll again.
    fn result(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Progress {
        if ports.game.keepers_button().is_some() {
            return self.next(Step::Keepers);
        }
        let rod = rod_text(ports.game);
        let changed = rod.as_ref().is_some_and(|rod| Some(rod) != self.before.as_ref());
        log::debug!("Auto enchant: waiting for the roll, hotbar reads {rod:?}, changed {changed}");
        if !changed && now.saturating_duration_since(since) < RESULT_WAIT {
            return Progress::Running;
        }
        // The last click went in and its window closed. A roll can give the enchant the rod already had, so a
        // text that stays the same still counts as a roll; the card check below reads what the rod has.
        self.rolls += 1;
        if let Some(rod) = rod {
            self.before = Some(rod);
        }
        self.next(Step::Verify { since: now })
    }

    /// Reads the new enchant off the rod's card once the card agrees with the hotbar, then decides.
    fn verify(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Progress {
        let rod = self.before.clone().unwrap_or_default();
        let enchants = enchants(ports.game, &rod).unwrap_or_default();
        let agrees = !enchants.is_empty() && enchants.iter().all(|enchant| has_words(&rod, enchant));
        log::debug!("Auto enchant: checking the card, enchants {enchants:?} against {rod:?}, agrees {agrees}");
        if !agrees {
            if now.saturating_duration_since(since) >= RESULT_WAIT {
                return self.fail(format!("the rod's card does not show the enchant on the hotbar ({rod})"));
            }
            return Progress::Running;
        }
        log::info!("Auto enchant: roll {} gave {} ({rod})", self.rolls, enchants.join(" + "));
        self.roll_started = None;
        if self.goal.hit(&enchants).is_some() {
            return Progress::Done(Outcome::Hit { rod, rolls: self.rolls });
        }
        if !holds_relic(ports.game) {
            return Progress::Done(Outcome::OutOfRelics { rod, rolls: self.rolls });
        }
        if self.rolls >= self.goal.max_rolls {
            return Progress::Done(Outcome::MaxRolls { rod, rolls: self.rolls });
        }
        self.next(Step::Rest { until: now + BETWEEN_ROLLS })
    }

    fn next(&mut self, step: Step) -> Progress {
        log::debug!("Auto enchant: step {:?} -> {step:?}", self.step);
        self.step = step;
        self.sent_at = None;
        self.tries = 0;
        Progress::Running
    }

    fn due(&self, now: Instant) -> bool {
        self.due_after(now, SHOW_WAIT)
    }

    fn due_after(&self, now: Instant, wait: Duration) -> bool {
        self.sent_at.is_none_or(|sent| now.saturating_duration_since(sent) >= wait)
    }

    fn sent(&mut self, now: Instant) {
        self.sent_at = Some(now);
        self.tries += 1;
    }

    /// Starts a click on the middle of `button`, or ends the run when it is missing or was clicked enough.
    fn click_on(&mut self, now: Instant, button: Option<Rect>, what: &str, ports: &mut Ports) -> Result<Progress, InputError> {
        if self.tries >= TRIES {
            return Ok(self.fail(format!("{what} did nothing")));
        }
        let Some(rect) = button else {
            return Ok(self.fail(format!("{what} is not on screen")));
        };
        let Some(at) = screen_point(rect, ports) else {
            return Ok(self.fail(format!("{what} is outside the game window")));
        };
        log::debug!("Auto enchant: clicking {what} at {at:?} (try {} in step {:?})", self.tries + 1, self.step);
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
                // The button goes down only where it was aimed, with Roblox in front: a moved mouse or a
                // window that changed hands must not get the click.
                let on_target = ports.window.cursor().is_some_and(|cursor| (cursor.x - at.x).abs() <= CURSOR_SLACK && (cursor.y - at.y).abs() <= CURSOR_SLACK);
                log::debug!("Auto enchant: button down at {at:?}, cursor on target {on_target}");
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

/// The hotbar text of the leftmost slot, which holds the rod: "<enchant> <affix> <rod>".
fn rod_text(game: &mut dyn EnchantGame) -> Option<String> {
    let mut slots = game.hotbar()?;
    slots.sort_by(|a, b| a.0.unwrap_or(f32::MAX).total_cmp(&b.0.unwrap_or(f32::MAX)));
    let text = slots.into_iter().next().map(|(_, text)| text.split_whitespace().collect::<Vec<_>>().join(" "))?;
    // Slot 1 holds the rod in Fisch; anything else there (a relic, an empty slot) is not read as one.
    (!text.is_empty() && !text.to_lowercase().split(' ').any(|word| word == "relic")).then_some(text)
}

/// The rod's enchants: from its card, or from its hotbar text when the card is not loaded (the game only builds the
/// cards near the bag's view). What stands before the rod's own name there is an enchant or an affix, so every run
/// of those words counts: an affix can end the run early, which spends nothing, but no wanted enchant is missed.
fn enchants(game: &mut dyn EnchantGame, rod: &str) -> Option<Vec<String>> {
    game.equipped_enchants().or_else(|| {
        let words: Vec<&str> = rod.split_whitespace().collect();
        let own_words = |tool: String| {
            let name: Vec<&str> = tool.split_whitespace().collect();
            let ends = |end: &[&str]| end.iter().zip(&name).all(|(a, b)| a.eq_ignore_ascii_case(b));
            (!name.is_empty() && name.len() <= words.len() && ends(&words[words.len() - name.len()..])).then_some(name.len())
        };
        let own = game.carried_tools().into_iter().filter_map(own_words).max()?;
        let before = &words[..words.len() - own];
        let runs = (0..before.len()).flat_map(|from| (from + 1..=before.len()).map(move |to| before[from..to].join(" ")));
        Some(runs.collect())
    })
}

fn holds_relic(game: &mut dyn EnchantGame) -> bool {
    game.held_tool().is_some_and(|name| name.to_lowercase().split_whitespace().any(|word| word == "relic"))
}

/// `text` has the words of `wanted` in a row, in any case. "Storming Tryhard Flimsy Rod" has "storming".
fn has_words(text: &str, wanted: &str) -> bool {
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    let wanted: Vec<String> = wanted.split_whitespace().map(str::to_lowercase).collect();
    !wanted.is_empty() && words.windows(wanted.len()).any(|run| run == wanted.as_slice())
}

/// Splits the Settings field "Storming, Sea King" into enchant names.
pub fn parse_targets(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::ClientRect;
    use std::cell::RefCell;
    use std::rc::Rc;

    const TICK: Duration = Duration::from_millis(10);

    /// A small game: an inventory, the two questions and a hotbar whose first slot changes on each roll.
    struct World {
        inventory: bool,
        question: bool,
        prompt: bool,
        /// The next rolls give these enchants in turn.
        rolls: Vec<&'static str>,
        enchant: &'static str,
        relics: u32,
        clicks: Vec<&'static str>,
        keys: u32,
        /// Clicks on these buttons do nothing.
        dead: Vec<&'static str>,
        cursor: Option<ScreenPoint>,
        down: bool,
        foreground: bool,
        /// Confirm rolls at once, without "The Keepers Await".
        no_prompt: bool,
        /// The player holds the mouse elsewhere.
        mouse_moved: bool,
        /// The bag does not show the rod's card.
        no_card: bool,
    }

    impl World {
        fn new() -> Self {
            World {
                inventory: false,
                question: false,
                prompt: false,
                rolls: vec!["Lucky", "Storming"],
                enchant: "Hasty",
                relics: 5,
                clicks: Vec::new(),
                keys: 0,
                dead: Vec::new(),
                cursor: None,
                down: false,
                foreground: true,
                no_prompt: false,
                mouse_moved: false,
                no_card: false,
            }
        }

        fn roll(&mut self) {
            if self.relics > 0 {
                self.relics -= 1;
                self.enchant = if self.rolls.is_empty() { "Hasty" } else { self.rolls.remove(0) };
            }
        }

        fn button_at(&self, point: ScreenPoint) -> Option<&'static str> {
            [("enchant", enchant_rect()), ("confirm", confirm_rect()), ("keepers", keepers_rect())]
                .into_iter()
                .find(|(_, rect)| (point.x as f32 - (rect.x + rect.w / 2.0)).abs() < 3.0 && (point.y as f32 - (rect.y + rect.h / 2.0)).abs() < 3.0)
                .map(|(name, _)| name)
        }
    }

    fn enchant_rect() -> Rect {
        Rect { x: 100.0, y: 100.0, w: 40.0, h: 20.0 }
    }
    fn confirm_rect() -> Rect {
        Rect { x: 300.0, y: 300.0, w: 40.0, h: 20.0 }
    }
    fn keepers_rect() -> Rect {
        Rect { x: 500.0, y: 200.0, w: 40.0, h: 20.0 }
    }

    #[derive(Clone)]
    struct Shared(Rc<RefCell<World>>);

    impl EnchantGame for Shared {
        fn held_tool(&mut self) -> Option<String> {
            Some(if self.0.borrow().relics > 0 { "Enchant Relic".into() } else { String::new() })
        }
        fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
            let enchant = self.0.borrow().enchant;
            Some(vec![(Some(200.0), "Steady Harpoon Gun".into()), (Some(100.0), format!("{enchant} Tryhard  Flimsy Rod"))])
        }
        fn equipped_enchants(&mut self) -> Option<Vec<String>> {
            let world = self.0.borrow();
            (!world.no_card).then(|| vec![world.enchant.to_string()])
        }
        fn carried_tools(&mut self) -> Vec<String> {
            ["Enchant Relic", "Rod", "Flimsy Rod", "Equipment Bag"].map(str::to_string).to_vec()
        }
        fn inventory_open(&mut self) -> bool {
            self.0.borrow().inventory
        }
        fn enchant_button(&mut self) -> Option<Rect> {
            self.0.borrow().inventory.then(enchant_rect)
        }
        fn confirm_button(&mut self) -> Option<Rect> {
            self.0.borrow().question.then(confirm_rect)
        }
        fn keepers_button(&mut self) -> Option<Rect> {
            self.0.borrow().prompt.then(keepers_rect)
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
            let world = self.0.borrow();
            if world.mouse_moved { Some(ScreenPoint { x: 0, y: 0 }) } else { world.cursor }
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
            let Some(button) = world.cursor.and_then(|at| world.button_at(at)) else { return Ok(()) };
            world.clicks.push(button);
            if world.dead.contains(&button) {
                return Ok(());
            }
            match button {
                "enchant" if world.inventory => world.question = true,
                "confirm" if world.question => {
                    world.question = false;
                    if world.no_prompt {
                        world.roll();
                    } else {
                        world.prompt = true;
                    }
                }
                "keepers" if world.prompt => {
                    world.prompt = false;
                    world.roll();
                }
                _ => {}
            }
            Ok(())
        }
        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            if key == Key::G {
                world.keys += 1;
                world.inventory = !world.inventory;
            }
            Ok(())
        }
        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            self.0.borrow_mut().cursor = Some(to);
            Ok(())
        }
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

    fn goal(targets: &[&str]) -> Goal {
        Goal { targets: targets.iter().map(|t| t.to_string()).collect(), max_rolls: 50 }
    }

    #[test]
    fn it_rolls_until_a_wanted_enchant_and_clicks_only_the_three_buttons() {
        let (progress, world) = run(World::new(), goal(&["storming"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Hit { rod: "Storming Tryhard Flimsy Rod".into(), rolls: 2 }));
        let world = world.borrow();
        assert_eq!(world.clicks, ["enchant", "confirm", "keepers", "enchant", "confirm", "keepers"]);
        assert_eq!((world.relics, world.keys, world.inventory, world.down), (3, 2, false, false), "two relics used, inventory opened and closed again, button up");
    }

    #[test]
    fn a_roll_without_the_keepers_prompt_is_read_too() {
        let mut world = World::new();
        world.no_prompt = true;
        let (progress, world) = run(world, goal(&["storming"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Hit { rod: "Storming Tryhard Flimsy Rod".into(), rolls: 2 }));
        assert_eq!(world.borrow().clicks, ["enchant", "confirm", "enchant", "confirm"]);
    }

    #[test]
    fn a_roll_that_gives_the_same_enchant_counts_and_is_checked() {
        let mut world = World::new();
        world.rolls = vec!["Hasty", "Storming"];
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Hit { rod: "Storming Tryhard Flimsy Rod".into(), rolls: 2 }));
        assert_eq!(world.borrow().relics, 3);
    }

    #[test]
    fn without_the_rods_card_the_enchant_is_read_from_the_hotbar() {
        let mut world = World::new();
        world.no_card = true;
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Hit { rod: "Storming Tryhard Flimsy Rod".into(), rolls: 2 }));
        assert_eq!(world.borrow().relics, 3);
        let mut game = Shared(world);
        assert_eq!(enchants(&mut game, "Sea King Flimsy Rod").unwrap(), ["Sea", "Sea King", "King"]);
        assert_eq!(enchants(&mut game, "Flimsy Rod").unwrap(), Vec::<String>::new());
        assert_eq!(enchants(&mut game, "Long Noiseform"), None, "an unknown rod is not guessed at");
    }

    #[test]
    fn a_moved_mouse_gets_no_click() {
        let mut world = World::new();
        world.mouse_moved = true;
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(10));
        assert!(matches!(progress, Progress::Done(Outcome::Failed { rolls: 0, .. })), "{progress:?}");
        let world = world.borrow();
        assert!(world.clicks.is_empty() && !world.down && world.relics == 5);
    }

    #[test]
    fn a_rod_that_already_has_a_wanted_enchant_is_not_rolled() {
        let (progress, world) = run(World::new(), goal(&["Hasty"]), Duration::from_secs(10));
        assert_eq!(progress, Progress::Done(Outcome::Hit { rod: "Hasty Tryhard Flimsy Rod".into(), rolls: 0 }));
        assert!(world.borrow().clicks.is_empty() && world.borrow().keys == 0);
    }

    #[test]
    fn without_a_relic_in_hand_nothing_is_clicked() {
        let mut world = World::new();
        world.relics = 0;
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(10));
        assert_eq!(progress, Progress::Done(Outcome::Failed { reason: "hold a relic first".into(), rolls: 0 }));
        assert!(world.borrow().clicks.is_empty());
    }

    #[test]
    fn the_run_ends_when_the_relics_run_out() {
        let mut world = World::new();
        world.relics = 1;
        let (progress, _) = run(world, goal(&["Abyssal"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::OutOfRelics { rod: "Lucky Tryhard Flimsy Rod".into(), rolls: 1 }));
    }

    #[test]
    fn the_run_ends_after_the_most_rolls() {
        let goal = Goal { targets: vec!["Abyssal".into()], max_rolls: 1 };
        let (progress, world) = run(World::new(), goal, Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::MaxRolls { rod: "Lucky Tryhard Flimsy Rod".into(), rolls: 1 }));
        assert_eq!(world.borrow().relics, 4);
    }

    #[test]
    fn a_button_that_does_nothing_ends_the_run_after_three_tries() {
        let mut world = World::new();
        world.dead = vec!["confirm"];
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::Failed { reason: "the Confirm button did nothing".into(), rolls: 0 }));
        let world = world.borrow();
        assert_eq!(world.clicks.iter().filter(|c| **c == "confirm").count(), 3);
        assert!(!world.clicks.contains(&"keepers") && world.relics == 5, "no relic spent");
    }

    #[test]
    fn the_run_stops_when_roblox_is_not_in_front() {
        let mut world = World::new();
        world.foreground = false;
        let (progress, world) = run(world, goal(&["Storming"]), Duration::from_secs(5));
        assert_eq!(progress, Progress::Done(Outcome::Failed { reason: "Roblox is not in front".into(), rolls: 0 }));
        assert!(world.borrow().clicks.is_empty());
    }

    #[test]
    fn a_target_that_is_only_part_of_the_rod_name_is_not_a_hit() {
        let (progress, world) = run(World::new(), Goal { targets: vec!["Flimsy".into()], max_rolls: 1 }, Duration::from_secs(60));
        assert_eq!(progress, Progress::Done(Outcome::MaxRolls { rod: "Lucky Tryhard Flimsy Rod".into(), rolls: 1 }));
        assert_eq!(world.borrow().relics, 4);
    }

    #[test]
    fn wanted_enchants_match_whole_names_in_any_case() {
        let goal = goal(&["sea king", "Lucky"]);
        assert_eq!(goal.hit(&["Sea King".into()]), Some("sea king".into()));
        assert_eq!(goal.hit(&["Unlucky".into(), "Sea".into()]), None);
        assert_eq!(parse_targets(" Storming, ,Sea King "), ["Storming", "Sea King"]);
    }
}
