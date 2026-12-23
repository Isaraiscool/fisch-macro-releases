// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto aquarium: between two catches, open the Personal Aquarium, wind the Fish Food list back to its start
//! with the mouse wheel, then click at a fixed rate on the first card's place while the wheel scrolls the list
//! on, so every card passes under the cursor, for the time the player chose. Then close the window. Never Claim.
//! A press goes down only when the cursor is inside a card's button that is fully inside the list, overlaps no
//! other card's button and says "Use", or "Buy: ..." with "buy food" on. A card outside the list keeps the place
//! it was last drawn at, so nothing else can be trusted.
//! A run that never saw the window open, or that put no click on a Use button, is skipped, never finished.
//! Each click on the Aquariums and Close buttons is a move, a short rest, a check of where the cursor really
//! is, and only then the press.
//! The game is read through `AquariumGame`, the window through `GameWindow`. Clicks and moves go through
//! `InputSink`, wheel notches through `WheelSink`. Every wait is a deadline on the `now` it is given.

pub mod dump;
pub mod schedule;
mod wheel;

use std::time::{Duration, Instant};

pub use wheel::{SendWheel, WheelSink};
#[cfg(any(test, feature = "dev-tools"))]
pub use wheel::DryWheel;

use crate::coords::{self, ClientRect, ScreenPoint};
use crate::input::{InputError, InputSink};
use crate::instance::Rect;
use crate::window::GameWindow;

/// How long the window may take to open after the Aquariums button is clicked.
/// How long a press on Aquariums gets before it is pressed again.
const OPEN_RETRY_AFTER: Duration = Duration::from_millis(1500);
/// Presses on Aquariums per run.
/// Aims at the Aquariums button before the feed is skipped for the cursor never landing on it.
const OPEN_AIM_TRIES: u32 = 5;
/// How long a run waits after an aim missed before it aims again, so a mouse in the player's hand has time to
/// come to rest: the tries then span about three seconds rather than a few ticks.
const OPEN_AIM_PAUSE: Duration = Duration::from_millis(500);
const OPEN_TRIES: u32 = 2;
const OPEN_WAIT: Duration = Duration::from_secs(3);
/// How long the window may take to close after its Close button is clicked.
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// How long a Close click may take to shut the window before Close is clicked again.
const CLOSE_RETRY: Duration = Duration::from_secs(1);
/// How many Close clicks a run makes before it gives up on the window.
const CLOSE_TRIES: u32 = 3;
/// How long a click keeps the button down.
const CLICK_HOLD: Duration = Duration::from_millis(50);
/// How long the cursor rests on a point before the button goes down, so the game sees the move first.
const CLICK_SETTLE: Duration = Duration::from_millis(200);
/// How long the open window may take to build its Fish Food list before the run gives up on it.
const FOOD_WAIT: Duration = Duration::from_secs(2);
/// How long a run lets the open window build its texts before it reads or clicks anything inside it.
const LOOK_SETTLE: Duration = Duration::from_millis(500);
/// How far the cursor may be from the point it was sent to and still count as there, in screen pixels.
const CURSOR_SLACK: i32 = 2;
/// How often the cursor is put back on the first card's place before the run gives up on it.
const AIM_TRIES: u32 = 10;
/// Where the centre of the first card's button is when the list is at its start, from the list's top left
/// corner, in GUI pixels. The wheel scrolls the list only while the cursor is on this row.
/// These are measured on a list `LIST_W` x `LIST_H` GUI pixels big and scaled to the list's real size: only a first
/// guess, used until the rewind has found the first card's real button and the slot is taken from that.
const SLOT_X: f32 = 93.5;
const SLOT_Y: f32 = 157.5;
const LIST_W: f32 = 398.0;
const LIST_H: f32 = 212.0;
/// The gap between two wheel notches. Notches sent faster are ignored by the game.
const NOTCH_GAP: Duration = Duration::from_millis(250);
/// The gap between wheel notches up while winding the list back: faster, since nothing is clicked meanwhile.
const REWIND_GAP: Duration = Duration::from_millis(100);
/// No press goes down this soon after a notch: the list is moving and its cards are not where memory says.
const NOTCH_SETTLE: Duration = Duration::from_millis(80);
/// The feeding goes in steps: this many clicks on the card under the cursor, then this many notches down.
const CLICKS_PER_STEP: u32 = 4;
const NOTCHES_PER_STEP: u32 = 2;
/// After the first burst of clicks, the run scrolls and clicks this many more times, then closes the window.
const ROUNDS: u32 = 6;
/// The gap between two clicks of the feeding: ten a second.
const CLICK_GAP: Duration = Duration::from_millis(100);
/// How many notches up a run may send to wind the list back to its start.
const REWIND_NOTCHES: u32 = 30;
/// A button may stick out of the list by this much and still count as fully inside, in GUI pixels.
const EDGE_SLACK: f32 = 1.0;
/// A run closes its window after this long, whatever it has done. The opening, the rewind of up to three
/// seconds, seven bursts of clicks, six scrolls and the closing take about a third of it.
const RUN_CAP: Duration = Duration::from_secs(30);

/// The longest a feeding run takes before it closes its window by itself.
pub fn run_cap() -> Duration {
    RUN_CAP
}

/// One card of the Fish Food list as memory holds it. The button's rectangle is not clipped to the list, and
/// for a card outside the list it is the place the card was last drawn at.
#[derive(Clone, Debug, PartialEq)]
pub struct FoodCard {
    /// The food's name.
    pub name: String,
    /// The text on the card's button: "Use" for an owned food, "Buy: 1500C$" for a shop food.
    pub label: String,
    pub button: Rect,
    /// The owned count ("x2") or the shop stock ("×2"), when the card shows one.
    pub amount: Option<String>,
}

/// The game as a feeding run sees it. Rectangles are in GUI pixels.
pub trait AquariumGame {
    /// The GUI viewport size, the space the rectangles are in.
    fn viewport(&mut self) -> Option<(f32, f32)>;
    fn open_button(&mut self) -> Option<Rect>;
    fn window_open(&mut self) -> bool;
    fn close_button(&mut self) -> Option<Rect>;
    /// Every card of the Fish Food list, leftmost first, whether it is in view or not.
    fn food_cards(&mut self) -> Vec<FoodCard>;
    /// The Fish Food list's visible area, which clips its cards. The wheel scrolls it while the cursor is on its first card.
    fn food_list(&mut self) -> Option<Rect>;
    /// Visible text of the window that says "Claim". These areas are never clicked.
    fn claim_zones(&mut self) -> Vec<Rect>;
    /// The open window as text, for a diagnostic file. It never holds the player's name.
    fn window_dump(&mut self) -> Option<String>;
}

/// Everything one run may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn AquariumGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
    pub wheel: &'a mut dyn WheelSink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Running,
    /// The window was seen open, at least one click landed on a Use button, and the window is closed.
    Finished,
    /// The run ended early for a stated reason. `Task::window_may_be_open` says whether the window needs closing.
    Skipped(String),
    /// A window left open by an earlier run is closed. Nothing was fed.
    Closed,
    /// The window would not close. Fishing must stop.
    Stopped(String),
}

/// The start conditions. A run starts only when all of them hold.
pub struct Gate {
    pub enabled: bool,
    /// A catch has ended since the last attempt. A skipped run is due again after the retry gap.
    pub catch_ready: bool,
    pub due: bool,
    /// Between casts with the mouse up (`Macro::at_cast_boundary`). Never during a reel.
    pub at_boundary: bool,
}

impl Gate {
    pub fn open(&self) -> bool {
        self.enabled && self.catch_ready && self.due && self.at_boundary
    }
}

/// One feeding run, driven by `update` on every tick.
pub struct Task {
    stage: Stage,
    /// Presses put on the Aquariums button so far.
    open_tries: u32,
    /// Times the cursor was aimed at the Aquariums button without landing on it (the player's own mouse, say).
    open_misses: u32,
    /// After a missed aim, the Aquariums button is not aimed at again before this.
    aim_again_at: Option<Instant>,
    /// When the run took its first step. The run's time cap counts from here.
    started: Option<Instant>,
    /// When the button held by the last click comes up.
    held_until: Option<Instant>,
    /// A click waiting for the cursor to settle on its target.
    aim: Option<Aim>,
    /// The cursor was moved by this run and is not back at the game centre yet.
    moved: bool,
    /// When the Aquariums button was clicked.
    open_clicked: Option<Instant>,
    /// The window was read as open at some point.
    seen_open: bool,
    /// The window was read as closed after it had been open.
    closed: bool,
    /// This run only closes a window that an earlier run left open.
    close_only: bool,
    /// The run also presses Buy on a shop food under the cursor, once per food. Off, it never presses a Buy button.
    buy_food: bool,
    /// The window is written out as text when it is open and shows no Use button.
    wants_dump: bool,
    dump: Option<String>,
    /// Presses that went down on a Use button.
    use_clicks: u32,
    /// Presses that went down on a Buy button.
    buy_clicks: u32,
}

enum Stage {
    Start,
    Opening { since: Instant },
    /// The window is open and is given time to build its Fish Food list.
    Looking { since: Instant },
    Feeding(Box<Feed>),
    Closing(Closing),
}

/// How a run that reached its closing ends.
#[derive(Clone)]
enum End {
    Fed,
    Skip(String),
}

/// What a pending click is meant to land on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Open,
    Close,
}

#[derive(Clone, Copy)]
struct Aim {
    target: Target,
    press_at: Instant,
}

/// The feeding: the list is wound back to its start, then clicked through while the wheel scrolls it on.
struct Feed {
    began: Instant,
    /// The first card's button centre, in GUI pixels, once the rewind found it. Until then the scaled guess is used.
    slot: Option<(f32, f32)>,
    /// The list is still being wound back to its start.
    rewinding: bool,
    /// Wheel notches sent up while rewinding.
    notches: u32,
    /// Card reads made while rewinding.
    reads: u32,
    /// The x of the leftmost trusted button at the last rewind read.
    last_left: Option<f32>,
    /// How often the cursor was put on the first card's place.
    aims: u32,
    /// The cursor was put there and rests until this time.
    settle_until: Option<Instant>,
    next_notch_at: Instant,
    next_click_at: Instant,
    /// Clicks left in the burst under way; at 0 the list is scrolled `NOTCHES_PER_STEP` notches instead.
    clicks_left: u32,
    /// Notches left in the scroll under way.
    notches_left: u32,
    /// Bursts of clicks that are done.
    bursts: u32,
    /// A trusted Use button was read at some point.
    saw_use: bool,
    /// The shop foods a Buy press went down on, by name. Each is bought once in a run.
    bought: Vec<String>,
}

impl Feed {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            slot: None,
            rewinding: true,
            notches: 0,
            reads: 0,
            last_left: None,
            aims: 0,
            settle_until: None,
            next_notch_at: now,
            next_click_at: now,
            clicks_left: CLICKS_PER_STEP,
            notches_left: 0,
            bursts: 0,
            saw_use: false,
            bought: Vec::new(),
        }
    }
}

struct Closing {
    end: End,
    /// When closing was first tried, or when the Close button was clicked.
    since: Option<Instant>,
    clicked: bool,
    /// How many times Close was clicked.
    tries: u32,
}

impl Closing {
    fn because(end: End) -> Self {
        Self { end, since: None, clicked: false, tries: 0 }
    }
}

/// The game window in screen pixels, with the viewport its GUI rectangles are in.
#[derive(Clone, Copy)]
struct Frame {
    client: ClientRect,
    viewport: (f32, f32),
}

/// A rectangle on screen. Left and top are inside; right and bottom are not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl ScreenRect {
    fn contains(self, point: ScreenPoint) -> bool {
        point.x >= self.x0 && point.x < self.x1 && point.y >= self.y0 && point.y < self.y1
    }

    fn centre(self) -> ScreenPoint {
        ScreenPoint { x: (self.x0 + self.x1) / 2, y: (self.y0 + self.y1) / 2 }
    }
}

impl Frame {
    fn read(ports: &mut Ports) -> Option<Frame> {
        Some(Frame { client: ports.window.client_rect()?, viewport: ports.game.viewport()? })
    }

    fn point(self, x: f32, y: f32) -> Option<ScreenPoint> {
        coords::gui_to_screen((x, y), self.client, self.viewport)
    }

    fn screen(self, rect: Rect) -> Option<ScreenRect> {
        let top_left = self.point(rect.x, rect.y)?;
        let bottom_right = self.point(rect.x + rect.w, rect.y + rect.h)?;
        Some(ScreenRect { x0: top_left.x, y0: top_left.y, x1: bottom_right.x, y1: bottom_right.y })
    }

    fn centre(self, rect: Rect) -> Option<ScreenPoint> {
        self.screen(rect).map(ScreenRect::centre)
    }
}

impl Default for Task {
    fn default() -> Self {
        Self::new()
    }
}

impl Task {
    pub fn new() -> Self {
        Self {
            stage: Stage::Start,
            open_tries: 0,
            open_misses: 0,
            aim_again_at: None,
            started: None,
            held_until: None,
            aim: None,
            moved: false,
            open_clicked: None,
            seen_open: false,
            closed: false,
            close_only: false,
            buy_food: false,
            wants_dump: false,
            dump: None,
            use_clicks: 0,
            buy_clicks: 0,
        }
    }

    /// The run also buys one of each shop food that comes under the cursor, which spends C$.
    pub fn buy_food(mut self, buy_food: bool) -> Self {
        self.buy_food = buy_food;
        self
    }

    /// The run keeps the open window as text when it shows no Use button. See `take_dump`.
    pub fn with_dump(mut self, wants_dump: bool) -> Self {
        self.wants_dump = wants_dump;
        self
    }

    /// True for a run made by `closer`.
    pub fn closes_only(&self) -> bool {
        self.close_only
    }

    /// The window text of a run that found no Use button, once.
    pub fn take_dump(&mut self) -> Option<String> {
        self.dump.take()
    }

    /// A run that only closes the window an earlier run left open. It ends with `Progress::Closed`.
    pub fn closer() -> Self {
        Self { stage: Stage::Closing(Closing::because(End::Fed)), seen_open: true, close_only: true, ..Self::new() }
    }

    /// True when this run clicked the Aquariums button or saw the window open, and never saw it closed again.
    /// The caller must not fish until the window reads as closed.
    pub fn window_may_be_open(&self) -> bool {
        (self.open_clicked.is_some() || self.seen_open) && !self.closed
    }

    /// One step of the run. Any input error or a finished run releases the button and parks the cursor.
    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Progress {
        let progress = match self.step(now, ports) {
            Ok(progress) => progress,
            Err(error) => Progress::Stopped(format!("Windows refused an aquarium input: {error}")),
        };
        if progress != Progress::Running {
            self.aim = None;
            self.release_now(&mut *ports.input);
            self.park_cursor(ports);
        }
        progress
    }

    /// Ends the run early for `reason`, as when the user stops the macro. The window is closed on the next steps.
    pub fn cancel(&mut self, reason: &str, ports: &mut Ports) {
        self.release_now(&mut *ports.input);
        if !matches!(self.stage, Stage::Closing(_)) {
            self.close_with(reason);
        }
    }

    fn step(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        self.release_when_due(now, &mut *ports.input)?;
        if !ports.window.is_foreground() {
            self.release_held(&mut *ports.input)?;
            return Ok(Progress::Skipped("Roblox is not the active window, so the aquarium run stopped".into()));
        }
        let started = *self.started.get_or_insert(now);
        let over_cap = now.saturating_duration_since(started) >= run_cap();
        if over_cap && !matches!(self.stage, Stage::Closing(_)) {
            self.release_held(&mut *ports.input)?;
            self.cap_out();
            return Ok(Progress::Running);
        }
        if self.held_until.is_some() {
            return Ok(Progress::Running);
        }
        if let Some(aim) = self.aim {
            if now < aim.press_at {
                return Ok(Progress::Running);
            }
            self.aim = None;
            return self.press(aim.target, now, ports);
        }
        match self.stage {
            Stage::Start => self.start(now, ports),
            Stage::Opening { since } => self.opening(now, since, ports),
            Stage::Looking { since } => self.looking(now, since, ports),
            Stage::Feeding(_) => self.feeding(now, ports),
            Stage::Closing(_) => self.closing(now, ports),
        }
    }

    /// The run is out of time: its window is closed. It still counts as fed when a Use press went down.
    fn cap_out(&mut self) {
        log::warn!("Aquarium step: the run hit its time cap, {} bought, {} used, closing", self.buy_clicks, self.use_clicks);
        self.aim = None;
        if self.use_clicks > 0 {
            self.stage = Stage::Closing(Closing::because(End::Fed));
        } else if self.buy_clicks > 0 {
            self.close_with(&format!("the aquarium run took too long ({} food bought, none used)", self.buy_clicks));
        } else {
            self.close_with("the aquarium run took too long");
        }
    }

    fn start(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        let open = ports.game.window_open();
        log::info!("Aquarium step: start, window open {open}, button {:?}", ports.game.open_button());
        if open {
            self.seen_open = true;
            return self.begin_feeding(now, ports);
        }
        if self.aim_again_at.is_some_and(|at| now < at) {
            return Ok(Progress::Running);
        }
        let Some(point) = open_point(ports) else {
            return Ok(Progress::Skipped("the Aquariums button was not found".into()));
        };
        self.open_tries += 1;
        self.aim_at(point, Target::Open, now, ports)?;
        Ok(Progress::Running)
    }

    fn opening(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if ports.game.window_open() {
            self.seen_open = true;
            return self.begin_feeding(now, ports);
        }
        let waited = now.saturating_duration_since(since);
        // Roblox sometimes drops the first click after it takes focus: press the button once more.
        if waited >= OPEN_RETRY_AFTER && self.open_tries < OPEN_TRIES {
            log::info!("Aquarium step: the window did not open after {} ms, pressing Aquariums again", waited.as_millis());
            self.stage = Stage::Start;
            return self.start(now, ports);
        }
        if waited < OPEN_WAIT {
            return Ok(Progress::Running);
        }
        Ok(Progress::Skipped("the aquarium window did not open in time".into()))
    }

    /// The window is open: its Fish Food list is looked for from now on.
    fn begin_feeding(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        self.stage = Stage::Looking { since: now };
        self.looking(now, now, ports)
    }

    /// Lets the window settle, then starts the feeding with a rewind of the list. Without a list the run is skipped.
    fn looking(&mut self, now: Instant, since: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.window_open() {
            self.close_with("the aquarium window closed before the feeding");
            return Ok(Progress::Running);
        }
        let waited = now.saturating_duration_since(since);
        // Let the window finish opening before anything is clicked inside it.
        if waited < LOOK_SETTLE {
            return Ok(Progress::Running);
        }
        let Some(list) = ports.game.food_list() else {
            if waited < FOOD_WAIT {
                return Ok(Progress::Running);
            }
            log::info!("Aquarium step: the window is open, the Fish Food list was not found");
            return Ok(self.give_up_on_use(ports));
        };
        log::info!("Aquarium step: begin feeding, list {}, buying {}", show_rect(list), self.buy_food);
        self.stage = Stage::Feeding(Box::new(Feed::new(now)));
        Ok(Progress::Running)
    }

    /// No Use button could be pressed: the window is kept as text when asked for, and the run is skipped.
    fn give_up_on_use(&mut self, ports: &mut Ports) -> Progress {
        if self.wants_dump {
            self.dump = ports.game.window_dump();
        }
        self.close_with("the Fish Food Use button was not found");
        Progress::Running
    }

    /// One step of the feeding. The cursor is kept on the first card's place: the wheel scrolls the list only
    /// there, and the cards pass under it.
    fn feeding(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.window_open() {
            if self.use_clicks > 0 {
                log::info!("Aquarium step: the window closed after a Use click, feeding is done");
                self.stage = Stage::Closing(Closing::because(End::Fed));
            } else {
                self.close_with("the aquarium window closed before the feeding");
            }
            return Ok(Progress::Running);
        }
        let Some(frame) = Frame::read(ports) else {
            self.close_with("the game window could not be read");
            return Ok(Progress::Running);
        };
        let Some(list) = ports.game.food_list() else {
            self.close_with("the Fish Food list was not found");
            return Ok(Progress::Running);
        };
        let found = match &self.stage {
            Stage::Feeding(feed) => feed.slot,
            _ => None,
        };
        let (slot_x, slot_y) = found.unwrap_or_else(|| guessed_slot(list));
        let Some(slot) = frame.point(slot_x, slot_y) else {
            self.close_with("the game window could not be read");
            return Ok(Progress::Running);
        };
        let Stage::Feeding(feed) = &mut self.stage else { return Ok(Progress::Running) };
        if !cursor_near(slot, ports) {
            if feed.settle_until.is_some_and(|until| now < until) {
                return Ok(Progress::Running);
            }
            if feed.aims >= AIM_TRIES {
                self.close_with("the cursor could not be put on the Fish Food list");
                return Ok(Progress::Running);
            }
            if feed.aims == 0 {
                log::info!("Aquarium step: cursor to the first card's place at {slot:?}");
            }
            feed.aims += 1;
            feed.settle_until = Some(now + CLICK_SETTLE);
            self.arrive_at(slot, ports)?;
            return Ok(Progress::Running);
        }
        if feed.settle_until.is_some_and(|until| now < until) {
            return Ok(Progress::Running);
        }
        if feed.rewinding { self.rewind(now, list, ports) } else { self.click_through(now, list, frame, ports) }
    }

    /// Winds the list back: one notch up per `REWIND_GAP`, until the leftmost trusted button is read at the same
    /// place twice in a row, or `REWIND_NOTCHES` are sent.
    fn rewind(&mut self, now: Instant, list: Rect, ports: &mut Ports) -> Result<Progress, InputError> {
        let Stage::Feeding(feed) = &mut self.stage else { return Ok(Progress::Running) };
        if now < feed.next_notch_at {
            return Ok(Progress::Running);
        }
        let cards = ports.game.food_cards();
        if cards.is_empty() && now.saturating_duration_since(feed.began) < FOOD_WAIT {
            return Ok(Progress::Running);
        }
        let left = trusted(&cards, list).first().map(|card| card.button.x);
        let at_start = feed.reads > 0 && left.is_some() && left == feed.last_left;
        log::debug!("Aquarium step: rewind read, {} cards, leftmost trusted button {left:?}, {} notches sent, at start {at_start}", cards.len(), feed.notches);
        feed.reads += 1;
        if at_start || cards.is_empty() || feed.notches >= REWIND_NOTCHES {
            log::info!("Aquarium step: the list is at its start after {} notches up ({} cards, leftmost button at {left:?})", feed.notches, cards.len());
            feed.rewinding = false;
            // Aim at the first card's real button from now on, whatever the screen size made the cards.
            // Only a button at the list's left edge is the first card: one further right means the first is untrusted.
            if let Some(first) = trusted(&cards, list).first().filter(|first| first.button.x - list.x < list.w * 0.25) {
                let centre = (first.button.x + first.button.w / 2.0, first.button.y + first.button.h / 2.0);
                log::info!("Aquarium step: the first card's button is at {centre:?}, aiming there");
                feed.slot = Some(centre);
            }
            feed.next_click_at = now;
            feed.next_notch_at = now + NOTCH_GAP;
            return Ok(Progress::Running);
        }
        feed.last_left = left;
        feed.notches += 1;
        feed.next_notch_at = now + REWIND_GAP;
        ports.wheel.scroll_notch_up()?;
        Ok(Progress::Running)
    }

    /// Clicks `CLICKS_PER_STEP` times `CLICK_GAP` apart, then sends `NOTCHES_PER_STEP` notches down `NOTCH_GAP`
    /// apart, and again, `ROUNDS` times after the first burst. Before each
    /// press the cards are read again: the press goes down only with the cursor inside a trusted button that may
    /// be pressed, and on no Claim text.
    fn click_through(&mut self, now: Instant, list: Rect, frame: Frame, ports: &mut Ports) -> Result<Progress, InputError> {
        let buy_food = self.buy_food;
        let Stage::Feeding(feed) = &mut self.stage else { return Ok(Progress::Running) };
        if feed.clicks_left == 0 && feed.bursts > ROUNDS {
            log::info!("Aquarium step: {} bursts of clicks done, {} used, {} bought", feed.bursts, self.use_clicks, self.buy_clicks);
            return Ok(self.finish(ports));
        }
        if feed.clicks_left == 0 {
            // Scrolling: `NOTCHES_PER_STEP` notches `NOTCH_GAP` apart, then a new burst of clicks once the list settles.
            if now < feed.next_notch_at {
                return Ok(Progress::Running);
            }
            if feed.notches_left == 0 {
                feed.notches_left = NOTCHES_PER_STEP;
            }
            ports.wheel.scroll_notch_down()?;
            feed.notches_left -= 1;
            feed.next_notch_at = now + NOTCH_GAP;
            if feed.notches_left == 0 {
                feed.clicks_left = CLICKS_PER_STEP;
                feed.next_click_at = now + NOTCH_SETTLE;
            }
            return Ok(Progress::Running);
        }
        if now < feed.next_click_at {
            return Ok(Progress::Running);
        }
        let cards = ports.game.food_cards();
        let view = trusted(&cards, list);
        log::debug!("Aquarium step: card read, {} cards, {} trusted, {} clicks left in the burst", cards.len(), view.len(), feed.clicks_left);
        feed.saw_use |= view.iter().any(|card| is_use(&card.label));
        // Every click slot counts, pressed or not, so a burst always ends and the list moves on.
        feed.clicks_left -= 1;
        feed.next_click_at = now + CLICK_GAP;
        if feed.clicks_left == 0 {
            feed.bursts += 1;
            feed.next_notch_at = now + CLICK_GAP;
        }
        let Some(cursor) = ports.window.cursor() else {
            log::debug!("Aquarium step: press skipped, the cursor cannot be read");
            return Ok(Progress::Running);
        };
        let on = |rect: &Rect| frame.screen(*rect).is_some_and(|screen| screen.contains(cursor));
        let Some(card) = view.iter().find(|card| on(&card.button)) else {
            log::debug!("Aquarium step: press skipped, the cursor at {cursor:?} is on no trusted card button");
            return Ok(Progress::Running);
        };
        let buying = !is_use(&card.label);
        let reason = if !pressable(card, buy_food) {
            Some("the button may not be pressed (its label, buying off or sold out)")
        } else if buying && feed.bought.contains(&card.name) {
            Some("this food was already bought in this run")
        } else if ports.game.claim_zones().iter().any(&on) {
            Some("the cursor is on a Claim text")
        } else {
            None
        };
        if let Some(reason) = reason {
            log::debug!("Aquarium step: press skipped on {}: {reason}", show_card(card));
            return Ok(Progress::Running);
        }
        ports.input.mouse_left_down()?;
        self.held_until = Some(now + CLICK_HOLD);
        if buying {
            self.buy_clicks += 1;
            feed.bought.push(card.name.clone());
            log::info!("Aquarium step: press Buy on {}", show_card(card));
        } else {
            self.use_clicks += 1;
            log::info!("Aquarium step: press Use on {}", show_card(card));
        }
        Ok(Progress::Running)
    }

    /// The last burst is done: the run closes its window. Without a Use press it is skipped.
    fn finish(&mut self, ports: &mut Ports) -> Progress {
        if self.use_clicks == 0 {
            if matches!(&self.stage, Stage::Feeding(feed) if feed.saw_use) {
                self.close_with("no click could be put on a Use button");
                return Progress::Running;
            }
            return self.give_up_on_use(ports);
        }
        self.stage = Stage::Closing(Closing::because(End::Fed));
        Progress::Running
    }

    fn closing(&mut self, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        if !ports.game.window_open() {
            return Ok(self.shut(now));
        }
        self.seen_open = true;
        let Stage::Closing(closing) = &mut self.stage else { return Ok(Progress::Running) };
        let since = *closing.since.get_or_insert(now);
        let waited = now.saturating_duration_since(since);
        if closing.clicked {
            if waited < CLOSE_RETRY {
                return Ok(Progress::Running);
            }
            if closing.tries >= CLOSE_TRIES {
                return Ok(Progress::Stopped("the aquarium window would not close".into()));
            }
            // The click was lost: a busy game can drop one. Click Close again.
            log::info!("Aquarium step: the window is still open after Close, clicking it again");
            closing.clicked = false;
            closing.since = Some(now);
        } else if waited >= CLOSE_WAIT {
            return Ok(Progress::Stopped("the aquarium window would not close".into()));
        }
        match close_point(ports) {
            Some(point) => {
                self.aim_at(point, Target::Close, now, ports)?;
                Ok(Progress::Running)
            }
            None => Ok(Progress::Stopped("the aquarium window would not close: its Close button was not found".into())),
        }
    }

    /// The window reads as closed while closing. A window that was clicked open a moment ago is waited for,
    /// so it is closed once it shows up.
    fn shut(&mut self, now: Instant) -> Progress {
        let Stage::Closing(closing) = &self.stage else { return Progress::Running };
        let still_opening = self.open_clicked.is_some_and(|at| now.saturating_duration_since(at) < OPEN_WAIT);
        log::info!("Aquarium step: shut, seen open {}, still opening {still_opening}", self.seen_open);
        if !self.seen_open && still_opening {
            return Progress::Running;
        }
        self.closed = self.seen_open;
        if self.close_only {
            return Progress::Closed;
        }
        match closing.end.clone() {
            End::Skip(reason) => Progress::Skipped(reason),
            End::Fed if !self.seen_open => Progress::Skipped("the aquarium window was never seen open".into()),
            End::Fed if self.use_clicks == 0 => Progress::Skipped("no click landed on a Use button".into()),
            End::Fed => Progress::Finished,
        }
    }

    fn close_with(&mut self, reason: &str) {
        self.aim = None;
        self.stage = Stage::Closing(Closing::because(End::Skip(reason.into())));
    }

    /// Moves the cursor to `point`. The press follows `CLICK_SETTLE` later, once the cursor is checked.
    fn aim_at(&mut self, point: ScreenPoint, target: Target, now: Instant, ports: &mut Ports) -> Result<(), InputError> {
        log::info!("Aquarium step: aim {target:?} at {point:?}");
        self.arrive_at(point, ports)?;
        self.aim = Some(Aim { target, press_at: now + CLICK_SETTLE });
        Ok(())
    }

    /// Roblox only notices a hover after a real move inside the button: arrive one pixel off, then step onto it.
    fn arrive_at(&mut self, point: ScreenPoint, ports: &mut Ports) -> Result<(), InputError> {
        self.moved = true;
        ports.input.glide_cursor(ScreenPoint { x: point.x + 1, y: point.y + 1 })?;
        ports.input.move_cursor(point)
    }

    /// Presses the button when the real cursor is on the target. A cursor that is somewhere else is never clicked.
    fn press(&mut self, target: Target, now: Instant, ports: &mut Ports) -> Result<Progress, InputError> {
        let wanted = match target {
            Target::Open => matches!(self.stage, Stage::Start),
            Target::Close => matches!(self.stage, Stage::Closing(_)),
        };
        let on_target = wanted && cursor_on(target, ports);
        log::info!("Aquarium step: press {target:?}, wanted {wanted}, cursor on target {on_target}");
        if !on_target {
            if target == Target::Open && wanted && self.open_misses + 1 < OPEN_AIM_TRIES {
                // Aim again after a pause: a mouse moved by hand, or a window move, can pull the cursor off for
                // a moment.
                log::info!("Aquarium step: the cursor is at {:?}, off the Aquariums button; aiming again", ports.window.cursor());
                self.open_misses += 1;
                self.aim = None;
                self.aim_again_at = Some(now + OPEN_AIM_PAUSE);
                return Ok(Progress::Running);
            }
            return Ok(match target {
                Target::Open => Progress::Skipped("the cursor could not be put on the Aquariums button".into()),
                Target::Close => Progress::Running,
            });
        }
        ports.input.mouse_left_down()?;
        self.held_until = Some(now + CLICK_HOLD);
        match &mut self.stage {
            Stage::Start => {
                self.open_clicked = Some(now);
                self.stage = Stage::Opening { since: now };
            }
            Stage::Closing(closing) => {
                closing.clicked = true;
                closing.tries += 1;
                closing.since = Some(now);
            }
            Stage::Opening { .. } | Stage::Looking { .. } | Stage::Feeding(_) => {}
        }
        Ok(Progress::Running)
    }

    /// Puts the cursor back at the game centre, so the next cast does not click what the run pointed at.
    fn park_cursor(&mut self, ports: &mut Ports) {
        if !std::mem::take(&mut self.moved) || !ports.window.is_foreground() {
            return;
        }
        let Some(client) = ports.window.client_rect() else { return };
        if let Err(error) = ports.input.move_cursor(coords::client_centre(client)) {
            log::warn!("could not move the cursor back after the aquarium run: {error}");
        }
    }

    fn release_when_due(&mut self, now: Instant, sink: &mut dyn InputSink) -> Result<(), InputError> {
        if self.held_until.is_some_and(|due| now >= due) {
            self.release_held(sink)?;
        }
        Ok(())
    }

    fn release_held(&mut self, sink: &mut dyn InputSink) -> Result<(), InputError> {
        if self.held_until.take().is_some() {
            sink.mouse_left_up()?;
        }
        Ok(())
    }

    /// Releases the button and logs a failure, for the paths that cannot report it.
    fn release_now(&mut self, sink: &mut dyn InputSink) {
        if let Err(error) = self.release_held(sink) {
            log::warn!("could not release the mouse after the aquarium run: {error}");
        }
    }
}

/// The cards whose buttons may be clicked, leftmost first: fully inside `clip`, and overlapping no other card's
/// button. A card outside the list keeps a stale place, and a stale card can lie over a real one.
/// Where the first card's button should be on a list of this size, scaled from the one measured.
fn guessed_slot(list: Rect) -> (f32, f32) {
    (list.x + SLOT_X * list.w / LIST_W, list.y + SLOT_Y * list.h / LIST_H)
}

fn trusted(cards: &[FoodCard], clip: Rect) -> Vec<FoodCard> {
    let alone = |index: usize, card: &FoodCard| !cards.iter().enumerate().any(|(other, at)| other != index && overlap(card.button, at.button));
    let clear = cards.iter().enumerate().filter(|&(index, card)| inside(card.button, clip) && alone(index, card));
    let mut view: Vec<FoodCard> = clear.map(|(_, card)| card.clone()).collect();
    view.sort_by(|a, b| a.button.x.total_cmp(&b.button.x));
    view
}

/// True when `rect` has a size and lies inside `clip`, give or take `EDGE_SLACK`.
fn inside(rect: Rect, clip: Rect) -> bool {
    let across = rect.x >= clip.x - EDGE_SLACK && rect.x + rect.w <= clip.x + clip.w + EDGE_SLACK;
    let down = rect.y >= clip.y - EDGE_SLACK && rect.y + rect.h <= clip.y + clip.h + EDGE_SLACK;
    rect.w > 0.0 && rect.h > 0.0 && across && down
}

/// True when the two rectangles share any area. Touching edges do not count.
fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// The button of an owned food.
fn is_use(label: &str) -> bool {
    label.trim() == "Use"
}

/// The button of a shop food, as in "Buy: 1500C$".
fn is_buy(label: &str) -> bool {
    label.trim_start().starts_with("Buy:")
}

/// True when a shop card's stock reads as none: "×0" or "x0".
fn sold_out(amount: Option<&str>) -> bool {
    amount.is_some_and(|text| text.trim().trim_start_matches(['x', 'X', '×']).trim().parse::<u32>() == Ok(0))
}

/// True when the card's button may be pressed: it says "Use", or it says "Buy: ..." with stock left while
/// buying is on. No other button is ever pressed.
fn pressable(card: &FoodCard, buy_food: bool) -> bool {
    is_use(&card.label) || (buy_food && is_buy(&card.label) && !sold_out(card.amount.as_deref()))
}

/// True when the real cursor is where it was sent.
fn cursor_near(point: ScreenPoint, ports: &mut Ports) -> bool {
    ports.window.cursor().is_some_and(|cursor| (cursor.x - point.x).abs() <= CURSOR_SLACK && (cursor.y - point.y).abs() <= CURSOR_SLACK)
}

/// True when the real cursor is on `target`.
fn cursor_on(target: Target, ports: &mut Ports) -> bool {
    let (Some(cursor), Some(frame)) = (ports.window.cursor(), Frame::read(ports)) else { return false };
    let on = |rect: Rect| frame.screen(rect).is_some_and(|screen| screen.contains(cursor));
    match target {
        Target::Open => ports.game.open_button().is_some_and(on),
        Target::Close => ports.game.close_button().is_some_and(on),
    }
}

fn open_point(ports: &mut Ports) -> Option<ScreenPoint> {
    let rect = ports.game.open_button()?;
    Frame::read(ports)?.centre(rect)
}

fn close_point(ports: &mut Ports) -> Option<ScreenPoint> {
    let rect = ports.game.close_button()?;
    Frame::read(ports)?.centre(rect)
}

/// A rectangle for the log.
fn show_rect(rect: Rect) -> String {
    format!("{},{} {}x{}", rect.x, rect.y, rect.w, rect.h)
}

/// A card for the log: its food, its button's text, its count and where the button is.
fn show_card(card: &FoodCard) -> String {
    format!("{} [{}] {} at {}", card.name, card.label, card.amount.as_deref().unwrap_or("-"), show_rect(card.button))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The fake game is one screen of this size. GUI and screen pixels are the same.
    const VIEW: f32 = 1000.0;
    const OPEN_BUTTON: Rect = Rect { x: 900.0, y: 10.0, w: 40.0, h: 20.0 };
    const CLOSE_BUTTON: Rect = Rect { x: 600.0, y: 100.0, w: 20.0, h: 20.0 };
    /// The Fish Food list, the size it has in game. It clips its cards.
    const LIST: Rect = Rect { x: 400.0, y: 600.0, w: 398.0, h: 212.0 };
    /// The cards sit in a row, one every `CARD_GAP`. Each has one button, placed as in game.
    const CARD_W: f32 = 186.0;
    const CARD_GAP: f32 = 201.0;
    const BUTTON_INSET: f32 = 10.0;
    const BUTTON_Y: f32 = LIST.y + 141.0;
    const BUTTON_W: f32 = 167.0;
    const BUTTON_H: f32 = 33.0;
    /// How far one wheel notch moves the row of cards: half a card.
    const NOTCH: f32 = 100.0;
    /// The first card's place, where the run keeps the cursor.
    const SLOT: ScreenPoint = ScreenPoint { x: 494, y: 758 };
    /// A Claim text that sits over the first card's place.
    const CLAIM: Rect = Rect { x: 480.0, y: BUTTON_Y, w: 40.0, h: BUTTON_H };
    /// How far outside the list a card is when it is drawn for the last time.
    const LEFT_OVER: f32 = 12.0;
    /// Where a card that was never drawn is held.
    const NOWHERE: Rect = Rect { x: -500.0, y: BUTTON_Y, w: BUTTON_W, h: BUTTON_H };
    const TICK: Duration = Duration::from_millis(8);
    const LIMIT: Duration = Duration::from_secs(120);

    #[derive(Clone)]
    struct Food {
        name: &'static str,
        owned: bool,
        /// How many are owned, or how many the shop has left.
        count: u32,
        /// Where memory says the button is: the place the card was last drawn at.
        shown: Rect,
    }

    fn owned(name: &'static str, count: u32) -> Food {
        Food { name, owned: true, count, shown: NOWHERE }
    }

    fn shop(name: &'static str, count: u32) -> Food {
        Food { name, owned: false, count, shown: NOWHERE }
    }

    #[derive(Default)]
    struct World {
        now_ms: u64,
        foreground: bool,
        open_button: bool,
        open_refuses: bool,
        /// The window opens this long after the click instead of at once.
        open_delay_ms: Option<u64>,
        opens_at: Option<u64>,
        /// Where the real cursor is while the window is open, whatever was sent.
        drift: Option<ScreenPoint>,
        /// The player's hand holds the cursor at this point until this time (ms), whatever was sent.
        hand: Option<(ScreenPoint, u64)>,
        /// The window has a Fish Food list.
        list: bool,
        /// The list has cards.
        cards: bool,
        foods: Vec<Food>,
        /// A stale copy of a card that memory still holds. It is not on screen.
        ghost: Option<Rect>,
        /// The cards never stop moving in memory.
        jitter: bool,
        claim: Option<Rect>,
        close_refuses: bool,
        /// How many presses over Close the game ignores before one closes the window.
        closes_lost: u32,
        window_open: bool,
        /// How far the row of cards is scrolled.
        offset: f32,
        cursor: Option<ScreenPoint>,
        /// The cursor will not move from here, as if the player held the mouse.
        cursor_pinned: Option<ScreenPoint>,
        /// Moves that do not take, one each, before moves work again.
        moves_lost: u32,
        log: Vec<(u64, &'static str)>,
        /// Every Buy and Use that the game took, as "buy:Name" and "use:Name".
        presses: Vec<String>,
        /// Where the cursor was at each press of the button.
        downs: Vec<ScreenPoint>,
        /// How far the list was scrolled at each Use.
        offset_at_use: Vec<f32>,
        /// The cards show up this long after the window opened.
        cards_after_ms: u64,
        opened_ms: u64,
        dumps: usize,
        /// After each Use, memory holds no cards for this long while the game rebuilds the list.
        rebuild_ms: Option<u64>,
        blank_until: u64,
    }

    impl World {
        fn record(&mut self, what: &'static str) {
            self.log.push((self.now_ms, what));
        }

        /// Moves the fake clock and opens a window whose delay has passed.
        fn set_time(&mut self, now_ms: u64) {
            self.now_ms = now_ms;
            if self.opens_at.is_some_and(|at| now_ms >= at) {
                self.opens_at = None;
                self.window_open = true;
                self.opened_ms = now_ms;
                self.record("open");
            }
        }

        fn count(&self, name: &str) -> usize {
            self.times(name).len()
        }

        fn names(&self) -> Vec<&'static str> {
            self.log.iter().map(|(_, name)| *name).collect()
        }

        fn times(&self, name: &str) -> Vec<u64> {
            self.log.iter().filter(|(_, what)| *what == name).map(|(at, _)| *at).collect()
        }

        fn built(&self) -> bool {
            self.window_open && self.list && self.cards && self.now_ms >= self.opened_ms + self.cards_after_ms
        }

        /// How far the row can be scrolled: what does not fit in the list.
        fn end(&self) -> f32 {
            let content = self.foods.len() as f32 * CARD_GAP - (CARD_GAP - CARD_W);
            (content - LIST.w).max(0.0)
        }

        fn card_x(&self, index: usize) -> f32 {
            LIST.x + index as f32 * CARD_GAP - self.offset
        }

        /// Where the card's button really is.
        fn button(&self, index: usize) -> Rect {
            Rect { x: self.card_x(index) + BUTTON_INSET, y: BUTTON_Y, w: BUTTON_W, h: BUTTON_H }
        }

        /// Draws the cards that are in view. A card that has just left the list is drawn one last time a little
        /// outside the edge it left by, and keeps that place in memory however far the list scrolls on.
        fn draw(&mut self) {
            for index in 0..self.foods.len() {
                let x = self.card_x(index);
                let shown = self.foods[index].shown;
                if x < LIST.x + LIST.w && x + CARD_W > LIST.x {
                    self.foods[index].shown = self.button(index);
                } else if shown.x < LIST.x + LIST.w && shown.x + shown.w > LIST.x {
                    let frozen_x = if x < LIST.x { LIST.x - CARD_W - LEFT_OVER } else { LIST.x + LIST.w + LEFT_OVER };
                    self.foods[index].shown = Rect { x: frozen_x + BUTTON_INSET, ..shown };
                }
            }
        }

        /// Scrolls the row to `offset` with every card at its real place, as in a list that was just built.
        fn lay_out(&mut self, offset: f32) {
            self.offset = offset.min(self.end());
            for index in 0..self.foods.len() {
                self.foods[index].shown = self.button(index);
            }
        }

        /// One wheel notch. The row moves half a card when the cursor is on the list, and stops at its ends.
        fn wheel(&mut self, by: f32) {
            if self.built() && inside_rect(LIST, self.cursor) {
                self.offset = (self.offset + by).clamp(0.0, self.end());
                self.draw();
            }
        }

        /// A press on the button of card `index`: a Use takes one of the food, a Buy moves one from the shop.
        fn press_card(&mut self, index: usize) {
            let button = self.button(index);
            if button.x < LIST.x || button.x + button.w > LIST.x + LIST.w {
                self.record("partial");
            }
            let name = self.foods[index].name;
            if self.foods[index].owned {
                self.record("use");
                self.presses.push(format!("use:{name}"));
                self.offset_at_use.push(self.offset);
                self.foods[index].count -= 1;
                if self.foods[index].count == 0 {
                    self.foods.remove(index);
                }
                if let Some(ms) = self.rebuild_ms {
                    self.blank_until = self.now_ms + ms;
                }
            } else if self.foods[index].count == 0 {
                self.record("soldout");
            } else {
                self.record("buy");
                self.presses.push(format!("buy:{name}"));
                self.foods[index].count -= 1;
                let first_shop = self.foods.iter().filter(|food| food.owned).count();
                match self.foods.iter_mut().find(|food| food.owned && food.name == name) {
                    Some(food) => food.count += 1,
                    None => self.foods.insert(first_shop, owned(name, 1)),
                }
            }
            self.offset = self.offset.min(self.end());
            self.draw();
        }
    }

    type Shared = Rc<RefCell<World>>;

    /// A window with two owned foods and four shop foods, one of them sold out. The list is scrolled to its end,
    /// as it often is in game.
    fn fresh_world() -> Shared {
        let foods = vec![owned("Worm", 2), owned("Shrimp", 1), shop("Shrimp", 2), shop("Squid", 1), shop("Kelp", 3), shop("Truffle", 0)];
        let mut world = World { foreground: true, open_button: true, list: true, cards: true, foods, ..World::default() };
        world.lay_out(f32::MAX);
        Rc::new(RefCell::new(world))
    }

    fn inside_rect(rect: Rect, cursor: Option<ScreenPoint>) -> bool {
        cursor.is_some_and(|p| {
            let (x, y) = (p.x as f32, p.y as f32);
            x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h
        })
    }

    struct Game(Shared);
    struct Window(Shared);
    struct Pad(Shared);
    struct Wheel(Shared);

    impl AquariumGame for Game {
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((VIEW, VIEW))
        }

        fn open_button(&mut self) -> Option<Rect> {
            self.0.borrow().open_button.then_some(OPEN_BUTTON)
        }

        fn window_open(&mut self) -> bool {
            self.0.borrow().window_open
        }

        fn close_button(&mut self) -> Option<Rect> {
            self.0.borrow().window_open.then_some(CLOSE_BUTTON)
        }

        /// The cards as memory holds them: stale places for cards out of view, and the stale copy when there is one.
        fn food_cards(&mut self) -> Vec<FoodCard> {
            let world = self.0.borrow();
            if !world.built() || world.now_ms < world.blank_until {
                return Vec::new();
            }
            let shake = if world.jitter { (world.now_ms / 8 % 7) as f32 * 0.5 } else { 0.0 };
            let card = |food: &Food| FoodCard {
                name: food.name.into(),
                label: if food.owned { "Use".into() } else { "Buy: 1500C$".into() },
                button: Rect { x: food.shown.x + shake, ..food.shown },
                amount: Some(if food.owned { format!("x{}", food.count) } else { format!("×{}", food.count) }),
            };
            let mut cards: Vec<FoodCard> = world.foods.iter().map(card).collect();
            cards.extend(world.ghost.map(|button| FoodCard { name: "Ghost".into(), label: "Use".into(), button, amount: Some("x1".into()) }));
            cards
        }

        fn food_list(&mut self) -> Option<Rect> {
            let world = self.0.borrow();
            (world.window_open && world.list).then_some(LIST)
        }

        fn claim_zones(&mut self) -> Vec<Rect> {
            let world = self.0.borrow();
            world.claim.filter(|_| world.window_open).into_iter().collect()
        }

        fn window_dump(&mut self) -> Option<String> {
            let mut world = self.0.borrow_mut();
            world.dumps += 1;
            world.window_open.then(|| "PersonalAquarium [Frame]".to_string())
        }
    }

    impl GameWindow for Window {
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: VIEW as i32, h: VIEW as i32 })
        }

        fn is_foreground(&self) -> bool {
            self.0.borrow().foreground
        }

        fn cursor(&self) -> Option<ScreenPoint> {
            let world = self.0.borrow();
            if let Some((point, _)) = world.hand.filter(|&(_, until)| world.now_ms < until) {
                return Some(point);
            }
            world.drift.filter(|_| world.window_open).or(world.cursor)
        }
    }

    impl WheelSink for Wheel {
        /// A notch up brings the row back toward its start.
        fn scroll_notch_up(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.record("wheel up");
            world.wheel(-NOTCH);
            Ok(())
        }

        fn scroll_notch_down(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.record("wheel down");
            world.wheel(NOTCH);
            Ok(())
        }
    }

    impl InputSink for Pad {
        /// A press over the Aquariums button opens the window; a press over Close closes it, unless refused.
        /// A press on a card's real button inside the list buys or uses.
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.record("down");
            let cursor = world.cursor;
            world.downs.extend(cursor);
            if world.open_button && !world.window_open && !world.open_refuses && inside_rect(OPEN_BUTTON, cursor) {
                match world.open_delay_ms {
                    Some(delay) => world.opens_at = Some(world.now_ms + delay),
                    None => {
                        world.window_open = true;
                        world.opened_ms = world.now_ms;
                        world.record("open");
                    }
                }
            } else if !world.window_open {
            } else if !world.close_refuses && world.closes_lost > 0 && inside_rect(CLOSE_BUTTON, cursor) {
                world.closes_lost -= 1;
                world.record("close lost");
            } else if !world.close_refuses && inside_rect(CLOSE_BUTTON, cursor) {
                world.window_open = false;
                world.record("close");
            } else if world.claim.is_some_and(|zone| inside_rect(zone, cursor)) {
                world.record("claim");
            } else if world.built() && inside_rect(LIST, cursor) {
                let hit = (0..world.foods.len()).find(|&index| inside_rect(world.button(index), cursor));
                if let Some(index) = hit {
                    world.press_card(index);
                }
            }
            Ok(())
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            self.0.borrow_mut().record("up");
            Ok(())
        }

        fn tap_key(&mut self, _key: crate::input::Key) -> Result<(), InputError> {
            Ok(())
        }

        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.cursor = if world.moves_lost > 0 {
                world.moves_lost -= 1;
                world.cursor
            } else {
                Some(world.cursor_pinned.unwrap_or(to))
            };
            world.record("move");
            Ok(())
        }
    }

    fn with_ports<R>(shared: &Shared, run: impl FnOnce(&mut Ports) -> R) -> R {
        let mut game = Game(Rc::clone(shared));
        let window = Window(Rc::clone(shared));
        let mut pad = Pad(Rc::clone(shared));
        let mut wheel = Wheel(Rc::clone(shared));
        let mut ports = Ports { game: &mut game, window: &window, input: &mut pad, wheel: &mut wheel };
        run(&mut ports)
    }

    /// Ticks the task on fake time until it reports a result, or returns None at `until` after `from`.
    /// The clock goes on from where the world's clock stands, so a second call continues the first.
    fn drive(task: &mut Task, shared: &Shared, from: Instant, until: Duration) -> Option<Progress> {
        let mut now = from + Duration::from_millis(shared.borrow().now_ms);
        while now.duration_since(from) < until {
            shared.borrow_mut().set_time(now.duration_since(from).as_millis() as u64);
            let progress = with_ports(shared, |ports| task.update(now, ports));
            if progress != Progress::Running {
                return Some(progress);
            }
            now += TICK;
        }
        None
    }

    fn run_to_end(task: &mut Task, shared: &Shared) -> Progress {
        drive(task, shared, Instant::now(), LIMIT).expect("the run ends")
    }

    fn card(name: &str, label: &str, x: f32) -> FoodCard {
        FoodCard { name: name.into(), label: label.into(), button: Rect { x, y: BUTTON_Y, w: BUTTON_W, h: BUTTON_H }, amount: None }
    }

    /// The presses of one kind, sorted.
    fn presses_of(world: &World, kind: &str) -> Vec<String> {
        let mut found: Vec<String> = world.presses.iter().filter(|press| press.starts_with(kind)).cloned().collect();
        found.sort();
        found
    }

    #[test]
    fn a_run_without_buying_rewinds_the_list_and_uses_every_owned_food_and_never_buys() {
        let shared = fresh_world();
        assert!(shared.borrow().offset > 700.0, "the list starts scrolled to its end");
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);

        let world = shared.borrow();
        assert_eq!(world.names()[..5], ["move", "move", "down", "open", "up"]);
        assert_eq!(world.presses, ["use:Worm", "use:Worm", "use:Shrimp"], "every owned unit is used, leftmost first");
        assert_eq!(world.offset_at_use[0], 0.0, "the list was wound back to its start first");
        assert_eq!((world.count("buy"), world.count("soldout")), (0, 0), "no Buy button is pressed");
        assert_eq!(world.count("partial"), 0);
        assert_eq!(task.use_clicks, 3);
        assert!(world.downs[1..world.downs.len() - 1].iter().all(|at| *at == SLOT), "every feeding press is on the first card's place");
        assert_eq!(world.count("open"), 1);
        assert_eq!(world.count("close"), 1);
        assert_eq!(world.names()[world.names().len() - 4..], ["down", "close", "up", "move"]);
        assert_eq!(world.cursor, Some(ScreenPoint { x: 500, y: 500 }), "the cursor ends at the game centre");
        assert!(!world.window_open);
        assert!(!task.window_may_be_open());
        assert!(world.now_ms < run_cap().as_millis() as u64, "the run ends before its cap, at {} ms", world.now_ms);
    }

    #[test]
    fn a_run_that_buys_also_presses_buy_once_on_each_shop_food_in_stock_that_passes_the_cursor() {
        let shared = fresh_world();
        let mut task = Task::new().buy_food(true);
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);

        let world = shared.borrow();
        assert_eq!(presses_of(&world, "buy:"), ["buy:Kelp", "buy:Shrimp", "buy:Squid"], "one of each shop food that is in stock");
        assert!(presses_of(&world, "use:").len() >= 3, "the owned food is used as well: {:?}", world.presses);
        assert_eq!(world.count("soldout"), 0, "a sold out food is not pressed");
        assert_eq!(world.count("partial"), 0, "no button that is partly out of the list is pressed");
        assert_eq!((task.buy_clicks as usize, task.use_clicks as usize), (world.count("buy"), world.count("use")));
        assert_eq!(world.count("close"), 1);
        assert!(!world.window_open);
        assert!(world.now_ms < run_cap().as_millis() as u64, "the run ends before its cap, at {} ms", world.now_ms);
    }

    #[test]
    fn a_list_rebuilt_after_a_use_is_not_taken_for_its_end_and_the_shop_foods_are_still_bought() {
        let shared = fresh_world();
        shared.borrow_mut().rebuild_ms = Some(300);
        let mut task = Task::new().buy_food(true);
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        assert_eq!(presses_of(&world, "buy:"), ["buy:Kelp", "buy:Shrimp", "buy:Squid"], "{:?}", world.presses);
    }

    #[test]
    fn a_run_that_can_buy_nothing_still_uses_the_owned_food() {
        let shared = fresh_world();
        shared.borrow_mut().foods = vec![owned("Worm", 2), shop("Squid", 0), shop("Truffle", 0)];
        shared.borrow_mut().lay_out(f32::MAX);
        let mut task = Task::new().buy_food(true);
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        assert_eq!(world.presses, ["use:Worm", "use:Worm"]);
        assert_eq!((world.count("buy"), world.count("soldout")), (0, 0), "a shop food with no stock is skipped");
    }

    #[test]
    fn a_run_without_buying_never_presses_buy_even_when_no_food_is_owned() {
        let shared = fresh_world();
        shared.borrow_mut().foods = vec![shop("Squid", 2), shop("Kelp", 3), shop("Shrimp", 1)];
        shared.borrow_mut().lay_out(0.0);
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the Fish Food Use button was not found".into()));
        let world = shared.borrow();
        assert!(world.presses.is_empty());
        assert_eq!(world.count("down"), 2, "only the open and close clicks");
        assert!(world.count("wheel down") >= 3, "the shop cards did pass under the cursor");
        assert!(!world.window_open);
    }

    #[test]
    fn the_rewind_reaches_the_start_from_wherever_the_list_was() {
        for offset in [0.0, 100.0, 450.0, f32::MAX] {
            let shared = fresh_world();
            shared.borrow_mut().lay_out(offset);
            let from = shared.borrow().offset;
            let mut task = Task::new();
            assert_eq!(run_to_end(&mut task, &shared), Progress::Finished, "from {from}");
            let world = shared.borrow();
            assert_eq!(world.offset_at_use[0], 0.0, "from {from}");
            assert_eq!(world.presses[0], "use:Worm", "from {from}");
            let (ups, first_down) = (world.times("wheel up"), world.times("wheel down")[0]);
            assert!(ups.len() as f32 >= from / NOTCH, "enough notches up from {from}: {}", ups.len());
            assert!(ups.len() <= (from / NOTCH) as usize + 2, "no notch up once the list stands still, from {from}: {}", ups.len());
            assert!(ups.iter().all(|at| *at < first_down), "the list is wound back before it is clicked through");
            assert!(ups.windows(2).all(|pair| pair[1] - pair[0] >= REWIND_GAP.as_millis() as u64), "the notches are spaced out");
        }
    }

    #[test]
    fn the_feeding_is_seven_bursts_of_four_clicks_with_two_notches_between_them() {
        // Plenty of owned food on every card, so each click slot is a press and can be counted.
        let shared = fresh_world();
        let names = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"];
        shared.borrow_mut().foods = names.iter().map(|name| owned(name, 99)).collect();
        shared.borrow_mut().lay_out(f32::MAX);
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        let began = world.times("wheel up").last().copied().expect("the list was wound back first");
        let notches = world.times("wheel down");
        assert_eq!(notches.len(), (ROUNDS * NOTCHES_PER_STEP) as usize, "two notches in each of the six rounds");
        assert!(notches.windows(2).all(|pair| pair[1] - pair[0] >= 250), "notches down at least 250 ms apart");
        let presses: Vec<u64> = world.times("use");
        assert_eq!(presses.len(), ((ROUNDS + 1) * CLICKS_PER_STEP) as usize, "seven bursts of four clicks");
        assert!(presses.iter().all(|at| *at > began));
        let bursts: Vec<&[u64]> = presses.chunks(CLICKS_PER_STEP as usize).collect();
        for (index, burst) in bursts.iter().enumerate() {
            assert!(burst.windows(2).all(|pair| (100..130).contains(&(pair[1] - pair[0]))), "burst {index} is a click every 100 ms: {burst:?}");
            let before = notches.iter().filter(|notch| **notch < burst[0]).count();
            let inside = notches.iter().filter(|notch| **notch < burst[3]).count();
            assert_eq!((before, inside), (index * 2, index * 2), "burst {index} sits between its notches");
        }
        for press in &presses {
            let last_notch = world.log.iter().filter(|(at, name)| name.starts_with("wheel") && at <= press).map(|(at, _)| *at).next_back();
            assert!(last_notch.is_none_or(|at| press - at >= NOTCH_SETTLE.as_millis() as u64), "a press {press} ms right after a notch");
        }
        assert!(world.times("close")[0] < run_cap().as_millis() as u64);
        assert_eq!(world.count("down"), world.count("up"));
    }

    #[test]
    fn a_stale_copy_of_a_card_under_the_cursor_is_never_clicked_and_neither_is_a_button_it_lies_over() {
        let ghost = Rect { x: 420.0, y: BUTTON_Y, w: BUTTON_W, h: BUTTON_H };
        for buy_food in [false, true] {
            let shared = fresh_world();
            shared.borrow_mut().ghost = Some(ghost);
            let mut task = Task::new().buy_food(buy_food);
            let end = run_to_end(&mut task, &shared);
            assert!(matches!(end, Progress::Skipped(_)), "{end:?}");
            let world = shared.borrow();
            assert!(world.presses.is_empty(), "every button that passes the cursor lies under the stale copy");
            assert!(!world.downs.iter().any(|at| inside_rect(ghost, Some(*at))), "no press inside the stale copy");
            assert!(world.count("wheel down") >= 3, "the list was still scrolled through");
            assert!(!world.window_open);
        }
    }

    #[test]
    fn the_first_guess_of_the_slot_scales_with_the_list() {
        let measured = Rect { x: 0.0, y: 0.0, w: LIST_W, h: LIST_H };
        assert_eq!(guessed_slot(measured), (SLOT_X, SLOT_Y));
        let half = Rect { x: 100.0, y: 50.0, w: LIST_W / 2.0, h: LIST_H / 2.0 };
        assert_eq!(guessed_slot(half), (100.0 + SLOT_X / 2.0, 50.0 + SLOT_Y / 2.0));
    }

    #[test]
    fn only_use_and_buy_labels_are_pressed_and_buy_only_when_buying_is_on_and_stock_is_left() {
        assert!(is_use("Use") && is_use(" Use ") && !is_use("Used") && !is_use("use") && !is_use("Buy: 5C$"));
        assert!(is_buy("Buy: 1500C$") && !is_buy("Buy") && !is_buy("Use") && !is_buy("Claim"));
        assert!(sold_out(Some("×0")) && sold_out(Some("x0")) && sold_out(Some(" x0 ")));
        assert!(!sold_out(Some("×2")) && !sold_out(Some("x10")) && !sold_out(None) && !sold_out(Some("")));
        let with = |label: &str, amount: &str| FoodCard { amount: Some(amount.into()), ..card("Food", label, 0.0) };
        assert!(pressable(&with("Use", "x1"), false) && pressable(&with("Use", "x1"), true));
        assert!(!pressable(&with("Buy: 5C$", "×2"), false), "never a Buy with buying off");
        assert!(pressable(&with("Buy: 5C$", "×2"), true) && !pressable(&with("Buy: 5C$", "×0"), true));
        for label in ["Claim", "Used", "Sell", ""] {
            assert!(!pressable(&with(label, "x1"), true), "{label}");
        }
    }

    #[test]
    fn a_list_that_never_stands_still_is_still_clicked_through_its_rounds() {
        let shared = fresh_world();
        shared.borrow_mut().jitter = true;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished, "a Use press went down before the rounds were done");
        let world = shared.borrow();
        assert_eq!(world.count("buy"), 0);
        assert_eq!(world.count("wheel up"), REWIND_NOTCHES as usize, "the rewind gives up after its notches");
        assert_eq!(world.count("close"), 1);
        assert!(!world.window_open && !task.window_may_be_open());
        let cap = run_cap().as_millis() as u64;
        assert!(world.times("close")[0] < cap, "closed at {} ms", world.times("close")[0]);
        assert_eq!(world.count("down"), world.count("up"));
    }

    #[test]
    fn a_run_whose_clicks_all_land_on_claim_text_is_skipped_when_the_rounds_are_done() {
        let shared = fresh_world();
        shared.borrow_mut().jitter = true;
        shared.borrow_mut().claim = Some(CLAIM);
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("no click could be put on a Use button".into()));
        let world = shared.borrow();
        assert!(world.presses.is_empty());
        assert_eq!(world.count("close"), 1);
        assert!(!world.window_open && !task.window_may_be_open());
    }

    #[test]
    fn the_run_cap_leaves_room_for_the_whole_feeding() {
        assert_eq!(run_cap(), Duration::from_secs(30));
    }

    #[test]
    fn every_press_comes_a_settle_time_after_the_last_move() {
        let shared = fresh_world();
        let mut task = Task::new().buy_food(true);
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        for (index, (at, name)) in world.log.iter().enumerate() {
            if *name != "down" {
                continue;
            }
            let moved_at = world.log[..index].iter().rev().find(|(_, name)| *name == "move").expect("a press follows a move").0;
            assert!(at - moved_at >= CLICK_SETTLE.as_millis() as u64, "press {} ms after the move", at - moved_at);
        }
    }

    #[test]
    fn every_use_press_is_held_for_fifty_ms() {
        let shared = fresh_world();
        let mut task = Task::new();
        run_to_end(&mut task, &shared);

        let world = shared.borrow();
        assert_eq!(world.count("down"), world.count("up"), "every press is released");
        let used: Vec<usize> = (0..world.log.len()).filter(|&index| world.log[index].1 == "use").collect();
        assert_eq!(used.len(), 3);
        for index in used {
            assert_eq!((world.log[index - 1].1, world.log[index + 1].1), ("down", "up"));
            let hold = world.log[index + 1].0 - world.log[index - 1].0;
            assert!((50..58).contains(&hold), "hold {hold} ms");
        }
    }

    #[test]
    fn losing_roblox_mid_feed_reports_the_window_as_possibly_open() {
        let shared = fresh_world();
        let mut task = Task::new();
        let from = Instant::now();
        assert_eq!(drive(&mut task, &shared, from, Duration::from_secs(2)), None);
        assert!(shared.borrow().count("wheel up") > 0, "the feeding is under way");
        shared.borrow_mut().foreground = false;
        let before = (shared.borrow().count("move"), shared.borrow().count("wheel up"));
        assert!(matches!(drive(&mut task, &shared, from, LIMIT), Some(Progress::Skipped(_))));
        let world = shared.borrow();
        assert!(world.window_open);
        assert!(task.window_may_be_open());
        assert_eq!(world.count("down"), world.count("up"), "the button is released");
        assert_eq!((world.count("move"), world.count("wheel up")), before, "nothing is sent to another window");
    }

    #[test]
    fn a_cursor_that_is_not_where_it_was_sent_is_never_clicked_and_gets_no_wheel() {
        let shared = fresh_world();
        shared.borrow_mut().claim = Some(CLAIM);
        shared.borrow_mut().drift = Some(ScreenPoint { x: 490, y: 750 });
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Stopped("the aquarium window would not close".into()));
        let world = shared.borrow();
        assert_eq!(world.count("down"), 1, "only the open click: the real cursor sat on Claim text");
        assert_eq!((world.count("wheel up"), world.count("wheel down")), (0, 0));
        assert!(world.now_ms < 10_000, "the run gives up on the cursor long before its cap, at {} ms", world.now_ms);
        assert!(task.window_may_be_open());
    }

    #[test]
    fn a_click_never_lands_on_a_claim_zone_and_a_run_without_a_use_click_is_skipped_not_finished() {
        for buy_food in [false, true] {
            let shared = fresh_world();
            shared.borrow_mut().claim = Some(CLAIM);
            let mut task = Task::new().buy_food(buy_food);
            assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("no click could be put on a Use button".into()));
            let world = shared.borrow();
            assert_eq!(world.count("claim"), 0);
            assert!(!world.downs.iter().any(|at| inside_rect(CLAIM, Some(*at))), "no press inside the Claim text");
            assert_eq!(world.count("down"), 2, "only the open and close clicks");
            assert!(world.presses.is_empty());
            assert!(!world.window_open);
        }
    }

    #[test]
    fn only_buttons_fully_inside_the_list_that_overlap_no_other_are_trusted() {
        let cut_left = card("Cut", "Use", LIST.x - 150.0);
        let whole = card("Whole", "Use", LIST.x + 20.0);
        let cut_right = card("Edge", "Buy: 5C$", LIST.x + LIST.w - BUTTON_W + 2.0);
        let cut = vec![cut_right, whole.clone(), cut_left];
        assert_eq!(trusted(&cut, LIST), std::slice::from_ref(&whole));
        let frozen = card("Frozen", "Use", LIST.x + 100.0);
        let stacked = vec![whole.clone(), frozen];
        assert!(trusted(&stacked, LIST).is_empty(), "two buttons that overlap are both left out");
        let at_edge = card("Edge", "Use", LIST.x + LIST.w - BUTTON_W + 1.0);
        let row = vec![at_edge.clone(), whole.clone()];
        assert_eq!(trusted(&row, LIST), [whole.clone(), at_edge], "one pixel over the edge still counts, leftmost first");
        let above = vec![FoodCard { button: Rect { y: LIST.y - 20.0, ..whole.button }, ..whole }];
        assert!(trusted(&above, LIST).is_empty());
    }

    #[test]
    fn a_mouse_held_by_hand_for_a_moment_only_delays_the_open_click() {
        let shared = fresh_world();
        shared.borrow_mut().hand = Some((ScreenPoint { x: 5, y: 5 }, 1500));
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        assert!(world.downs.first().is_some_and(|at| !inside_rect(CLAIM, Some(*at))));
        assert!(!world.downs.contains(&ScreenPoint { x: 5, y: 5 }), "no click while the hand held the cursor");
    }

    #[test]
    fn a_mouse_held_by_hand_the_whole_time_skips_without_a_click_after_some_seconds() {
        let shared = fresh_world();
        shared.borrow_mut().hand = Some((ScreenPoint { x: 5, y: 5 }, u64::MAX));
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the cursor could not be put on the Aquariums button".into()));
        let world = shared.borrow();
        assert_eq!(world.count("down"), 0);
        assert!(world.now_ms >= 2000, "the run waited for the hand, {} ms", world.now_ms);
    }

    #[test]
    fn a_missing_aquariums_button_skips_without_a_click() {
        let shared = fresh_world();
        shared.borrow_mut().open_button = false;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the Aquariums button was not found".into()));
        assert!(shared.borrow().log.is_empty());
    }

    #[test]
    fn a_list_without_cards_closes_the_window_and_skips() {
        let shared = fresh_world();
        shared.borrow_mut().cards = false;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the Fish Food Use button was not found".into()));
        let world = shared.borrow();
        assert_eq!(world.names()[..5], ["move", "move", "down", "open", "up"]);
        assert_eq!(world.count("use"), 0);
        assert_eq!(world.names()[world.names().len() - 4..], ["down", "close", "up", "move"]);
        assert!(!world.window_open);
    }

    #[test]
    fn a_window_without_a_food_list_is_skipped_after_the_wait_with_no_notch() {
        let shared = fresh_world();
        shared.borrow_mut().list = false;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the Fish Food Use button was not found".into()));
        let world = shared.borrow();
        assert_eq!(world.count("down"), 2, "the open click and the close click");
        assert!(world.times("close")[0] >= world.opened_ms + FOOD_WAIT.as_millis() as u64);
        assert!(!world.window_open);
    }

    #[test]
    fn a_window_that_never_opens_is_skipped_after_the_wait() {
        let shared = fresh_world();
        shared.borrow_mut().open_refuses = true;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Skipped("the aquarium window did not open in time".into()));
        assert!(!shared.borrow().names().contains(&"close"));
        assert!(task.window_may_be_open(), "the click may still open the window later");
        assert_eq!(shared.borrow().cursor, Some(ScreenPoint { x: 500, y: 500 }), "the cursor leaves the Aquariums button");
    }

    #[test]
    fn a_window_that_opens_late_is_closed_by_a_closer_run() {
        let shared = fresh_world();
        shared.borrow_mut().open_delay_ms = Some(4_000);
        let mut task = Task::new();
        let from = Instant::now();
        assert!(matches!(drive(&mut task, &shared, from, LIMIT), Some(Progress::Skipped(_))));
        assert!(task.window_may_be_open());
        // The second press on Aquariums restarts the slow opening.
        shared.borrow_mut().set_time(7_000);
        assert!(shared.borrow().window_open);

        let mut closer = Task::closer();
        assert_eq!(run_to_end(&mut closer, &shared), Progress::Closed);
        let world = shared.borrow();
        assert!(!world.window_open);
        assert!(!closer.window_may_be_open());
        assert_eq!(world.count("down"), 3, "two open clicks and the close click, no feeding");
        assert_eq!(world.cursor, Some(ScreenPoint { x: 500, y: 500 }));
    }

    #[test]
    fn a_closer_run_waits_for_roblox_and_reports_the_window_still_open() {
        let shared = fresh_world();
        shared.borrow_mut().window_open = true;
        shared.borrow_mut().foreground = false;
        let mut closer = Task::closer();
        assert!(matches!(run_to_end(&mut closer, &shared), Progress::Skipped(_)));
        assert!(closer.window_may_be_open());
        assert!(shared.borrow().log.is_empty(), "nothing is sent to another window");
    }

    #[test]
    fn stopping_while_the_window_opens_waits_for_it_and_closes_it() {
        let shared = fresh_world();
        shared.borrow_mut().open_delay_ms = Some(500);
        let mut task = Task::new();
        let from = Instant::now();
        assert_eq!(drive(&mut task, &shared, from, Duration::from_millis(280)), None);
        assert_eq!(shared.borrow().count("down"), 1);
        with_ports(&shared, |ports| task.cancel("stopped by the user", ports));
        let progress = drive(&mut task, &shared, from, LIMIT).expect("the run ends");
        assert_eq!(progress, Progress::Skipped("stopped by the user".into()));
        let world = shared.borrow();
        assert_eq!(world.count("open"), 1);
        assert_eq!(world.count("close"), 1);
        assert!(!world.window_open);
        assert!(!task.window_may_be_open());
    }

    #[test]
    fn a_cursor_that_misses_the_aquariums_button_skips_without_a_click() {
        let shared = fresh_world();
        let mut task = Task::new();
        let from = Instant::now();
        assert_eq!(drive(&mut task, &shared, from, TICK), None);
        shared.borrow_mut().cursor = Some(ScreenPoint { x: 5, y: 5 });
        shared.borrow_mut().cursor_pinned = Some(ScreenPoint { x: 5, y: 5 });
        let progress = drive(&mut task, &shared, from, LIMIT).expect("the run ends");
        assert!(matches!(progress, Progress::Skipped(reason) if reason.contains("cursor")));
        assert_eq!(shared.borrow().count("down"), 0);
        assert!(!task.window_may_be_open());
    }

    #[test]
    fn a_cursor_knocked_off_the_aquariums_button_once_is_aimed_again_and_the_feed_goes_on() {
        let shared = fresh_world();
        let mut task = Task::new();
        let from = Instant::now();
        shared.borrow_mut().cursor = Some(ScreenPoint { x: 5, y: 5 });
        shared.borrow_mut().moves_lost = 2;
        let progress = drive(&mut task, &shared, from, LIMIT).expect("the run ends");
        assert_eq!(progress, Progress::Finished);
        assert!(shared.borrow().count("down") > 0);
    }

    #[test]
    fn a_finished_run_has_seen_the_window_open_and_clicked_use() {
        let shared = fresh_world();
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        assert!(task.seen_open && task.use_clicks > 0);
        assert_eq!(shared.borrow().count("use"), task.use_clicks as usize);
    }

    #[test]
    fn cards_that_are_built_a_moment_after_the_window_opens_are_waited_for() {
        let shared = fresh_world();
        shared.borrow_mut().cards_after_ms = 600;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        let world = shared.borrow();
        let used = world.times("use");
        assert!(!used.is_empty(), "a Use press");
        assert!(used[0] >= world.opened_ms + 600, "the press waits for the cards, pressed at {} ms", used[0]);
    }

    #[test]
    fn a_window_without_a_use_button_is_dumped_only_when_asked() {
        let shared = fresh_world();
        shared.borrow_mut().cards = false;
        let mut task = Task::new().with_dump(true);
        assert!(matches!(run_to_end(&mut task, &shared), Progress::Skipped(_)));
        assert_eq!(task.take_dump().as_deref(), Some("PersonalAquarium [Frame]"));
        assert_eq!(task.take_dump(), None);
        let mut plain = Task::new();
        assert!(matches!(run_to_end(&mut plain, &shared), Progress::Skipped(_)));
        assert_eq!(plain.take_dump(), None);
        assert_eq!(shared.borrow().dumps, 1);
    }

    #[test]
    fn a_window_that_will_not_close_stops_the_run() {
        let shared = fresh_world();
        shared.borrow_mut().close_refuses = true;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Stopped("the aquarium window would not close".into()));
    }

    #[test]
    fn a_lost_close_click_is_clicked_again_and_the_run_finishes() {
        let shared = fresh_world();
        shared.borrow_mut().closes_lost = 2;
        let mut task = Task::new();
        assert_eq!(run_to_end(&mut task, &shared), Progress::Finished);
        assert_eq!(shared.borrow().closes_lost, 0);
    }

    #[test]
    fn losing_roblox_stops_before_any_click() {
        let shared = fresh_world();
        shared.borrow_mut().foreground = false;
        let mut task = Task::new();
        assert!(matches!(run_to_end(&mut task, &shared), Progress::Skipped(reason) if reason.contains("not the active window")));
        assert!(shared.borrow().log.is_empty());
    }

    #[test]
    fn stopping_mid_feed_releases_and_closes_the_window() {
        let shared = fresh_world();
        let mut task = Task::new();
        let from = Instant::now();
        assert_eq!(drive(&mut task, &shared, from, Duration::from_secs(2)), None);
        with_ports(&shared, |ports| task.cancel("stopped by the user", ports));
        let progress = drive(&mut task, &shared, from, LIMIT).expect("the run ends");
        assert_eq!(progress, Progress::Skipped("stopped by the user".into()));
        let world = shared.borrow();
        assert!(!world.window_open);
        assert_eq!(world.names()[world.names().len() - 2..], ["up", "move"]);
        assert_eq!(world.count("down"), world.count("up"));
        assert!(!task.window_may_be_open());
    }

    #[test]
    fn a_run_starts_only_between_casts_and_when_due() {
        let open = Gate { enabled: true, catch_ready: true, due: true, at_boundary: true };
        assert!(open.open());
        assert!(!Gate { enabled: false, ..open }.open(), "off by default");
        assert!(!Gate { at_boundary: false, ..open }.open(), "never mid-reel");
        assert!(!Gate { catch_ready: false, ..open }.open(), "a skipped run waits for the next catch");
        assert!(!Gate { due: false, ..open }.open());
    }
}
