// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Auto harpoon: equip the harpoon gun, pick the roaming fish nearest the screen centre, aim a little ahead of it
//! and click. If the harpoon hits, a minigame opens: its round PULL button jumps around and is clicked once each
//! time it appears, until the progress bar is full. Then a short rest and the next fish.
//! Only the live `safezone.pull` button is ever clicked, never a template, a curse or a dark pull (the game
//! reads in `game.rs` hand this module only that one). Nothing is clicked while Roblox is not in front or
//! outside its client area.
//! The game is read through `HarpoonGame`, the window through `GameWindow`, and clicks go through `InputSink`.
//! Every wait is a deadline on the `now` it is given.

pub mod project;

use std::collections::{HashMap, HashSet};
use std::mem;
use std::time::{Duration, Instant};

use crate::coords::{self, ClientRect, ScreenPoint};
use crate::input::{InputError, InputSink, Key};
use crate::instance::Rect;
pub use crate::settings::HarpoonTarget;
use crate::fishnames;
use crate::settings::Settings;
use crate::window::GameWindow;
use project::Sample;

/// How long the harpoon gun gets to show up in hand after its slot key was pressed.
const EQUIP_WAIT: Duration = Duration::from_millis(600);
/// Attempts to get the harpoon gun into hand before the hunt gives up.
const EQUIP_TRIES: u32 = 3;
/// The least time between two "no fish" lines in the log.
const NO_FISH_LOG_GAP: Duration = Duration::from_secs(5);
/// How long the cursor rests on the aimed point before the button goes down, so the game sees the move first.
const AIM_SETTLE: Duration = Duration::from_millis(60);
/// How long a click keeps the button down.
const CLICK_HOLD: Duration = Duration::from_millis(50);
/// How long after a shot the minigame may take to open before the shot counts as a miss. A shot while the gun
/// reloads does nothing, so a short wait gets the next shot out soon after the reload ends.
const HIT_WAIT: Duration = Duration::from_millis(1200);
/// The biggest the PULL button gets on the 2048-wide GUI it was measured on, in GUI pixels (it pops in to about
/// 200). On a smaller screen it is smaller, so the biggest one seen this minigame is used once there is one.
const PULL_MAX_PX: f32 = 200.0;
/// A PULL button this big, as a part of the biggest size, is far enough in to be clicked. A button that has
/// stopped growing is clicked too, whatever its size.
const PULL_READY: f32 = 0.6;
/// A PULL button smaller than this, as a part of the biggest size, has left: the next one is clicked again.
const PULL_GONE: f32 = 0.15;
/// A PULL button smaller than this, in GUI pixels, is still popping in and is never clicked.
const PULL_MIN_PX: f32 = 12.0;
/// A PULL button whose size holds this long has stopped growing. Longer than a few game frames, so two reads of
/// one frame never look like a button that stopped.
const PULL_STABLE: Duration = Duration::from_millis(80);
/// A PULL button whose centre moves this far between two reads is a new one, in GUI pixels.
const PULL_JUMP_PX: f32 = 40.0;
/// After the cursor enters, the ring turns blue within about 30-45 ms; the first click comes this long after entering.
const PULL_BLUE_WAIT: Duration = Duration::from_millis(50);
/// Each PULL button gets one click: a hit puts the next button up at once. A button still there this long after
/// its click lost the click, and is clicked again.
const PULL_RETRY: Duration = Duration::from_millis(400);
/// How long a PULL click holds the button down: released on the next tick.
const PULL_HOLD: Duration = Duration::from_millis(1);
/// A bar that reached this, as a part of the track, was filled. A full bar alone does not end the minigame (live,
/// it can drain again while PULL buttons keep coming), so the hunt keeps pulling until the minigame closes.
const PROGRESS_FULL: f32 = 0.98;
/// A minigame that ended with the bar at least this full was won.
const PROGRESS_WON: f32 = 0.9;
/// The longest a minigame is given before it counts as lost. Long fights with rare fish pass 40 s live, so this
/// only bounds a minigame that keeps showing buttons forever.
const MINIGAME_CAP: Duration = Duration::from_secs(180);
/// An open minigame that shows no PULL button for this long is stuck: it counts as lost.
const MINIGAME_STUCK: Duration = Duration::from_secs(8);
/// An open minigame that shows no PULL button during the rest for this long will not close: the hunt halts.
const REST_STUCK: Duration = Duration::from_secs(45);
/// The name a fight carries when the hunt took over a minigame already on screen.
const TAKEN_OVER: &str = "(taken over)";
/// A fish missed this many times in a row is left alone for `MISS_SKIP_FOR`.
const MISS_SKIP: u32 = 3;
const MISS_SKIP_FOR: Duration = Duration::from_secs(30);
/// A fish is aimed at only once it has been watched for this long, so its velocity is known.
const WATCH_MIN: Duration = Duration::from_millis(100);
/// The older of the two samples a fish's velocity is taken from is at least this far behind the newer one.
const WATCH_SPAN: Duration = Duration::from_millis(200);
/// After the cursor settles, the crosshair's dot may take a few game frames to turn red. A white dot is read
/// again for this long before the shot is called off.
const DOT_WAIT: Duration = Duration::from_millis(120);
/// A fish the dot said was out of range is left alone for this long, so another one is tried.
const OUT_OF_RANGE_FOR: Duration = Duration::from_secs(3);

/// What a hunt is tuned by.
/// The rarity folders the roaming fish swim in, lowest first, as the game names them.
pub const RARITIES: [&str; 19] = [
    "Trash", "Common", "Uncommon", "Unusual", "Rare", "Legendary", "Mythical", "Exotic", "Secret", "Divine Secret", "Relic",
    "Fragment", "Gemstone", "Limited", "Limited+", "Apex", "Extinct", "Special", "Seed",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarpoonSettings {
    /// How far ahead of a moving fish the shot is aimed.
    pub lead: Duration,
    pub rest: Duration,
    /// The rarities never shot at, one bit per place in `RARITIES`.
    pub skip: u32,
    /// Which fish is aimed at when several are in view: the nearest or the rarest.
    pub target: HarpoonTarget,
    /// How long the cursor slides from where it is onto a new PULL button: most of the way at once, then it eases
    /// onto the button, so the game sees it move in and enter. Zero jumps straight onto the button.
    pub travel: Duration,
    /// The fish shot first when any is in view, as name keys (`fishnames::key`). Empty shoots by `target` alone.
    pub priority: Vec<String>,
}

impl HarpoonSettings {
    /// Whether fish of `rarity` are left alone. A rarity the list does not know is shot at.
    pub fn skips(&self, rarity: &str) -> bool {
        RARITIES.iter().position(|known| known.eq_ignore_ascii_case(rarity.trim())).is_some_and(|bit| self.skip & (1 << bit) != 0)
    }
}

/// How rare a rarity is, for the Rarest target. The normal ladder runs Trash (0) to Secret (8); every special rarity
/// (Relic, Fragment, Gemstone, Limited, Limited+, Apex, Extinct, Special, Seed) ranks above it, as does a rarity the
/// list does not know (a new tier in the game is likely a special one); Divine Secret ranks above everything.
/// Specials tie with each other, so the nearest of them is shot first.
pub fn rarity_rank(rarity: &str) -> usize {
    const SPECIAL: usize = 9;
    const DIVINE_SECRET: usize = 10;
    match RARITIES.iter().position(|known| known.eq_ignore_ascii_case(rarity.trim())) {
        Some(index) if index <= 8 => index,
        Some(9) => DIVINE_SECRET,
        _ => SPECIAL,
    }
}

/// The items whose fish is listed. A list of another length (the distances, without the player's place) is
/// kept as it is.
fn keep_listed<T>(items: Vec<T>, listed: &[bool]) -> Vec<T> {
    if items.len() != listed.len() {
        return items;
    }
    items.into_iter().zip(listed).filter(|(_, listed)| **listed).map(|(item, _)| item).collect()
}

/// Whether `RARITIES` knows this rarity.
fn known_rarity(rarity: &str) -> bool {
    RARITIES.iter().any(|known| known.eq_ignore_ascii_case(rarity.trim()))
}

impl Default for HarpoonSettings {
    fn default() -> Self {
        HarpoonSettings {
            lead: Duration::from_millis(250),
            rest: Duration::from_millis(crate::settings::DEFAULT_HARPOON_REST_MS),
            skip: 0,
            target: HarpoonTarget::Nearest,
            travel: Duration::from_millis(crate::settings::DEFAULT_HARPOON_TRAVEL_MS),
            priority: Vec::new(),
        }
    }
}

impl From<&Settings> for HarpoonSettings {
    fn from(settings: &Settings) -> Self {
        let skip = RARITIES
            .iter()
            .enumerate()
            .filter(|(_, rarity)| settings.harpoon_skip_rarities.iter().any(|skipped| skipped.eq_ignore_ascii_case(rarity)))
            .fold(0, |mask, (bit, _)| mask | (1 << bit));
        HarpoonSettings {
            lead: Duration::from_millis(settings.harpoon_lead_ms),
            rest: Duration::from_millis(settings.harpoon_rest_ms),
            skip,
            target: settings.harpoon_target,
            travel: Duration::from_millis(settings.harpoon_travel_ms),
            priority: settings.harpoon_priority_fish.iter().map(|name| fishnames::key(name)).filter(|key| !key.is_empty()).collect(),
        }
    }
}

/// One fish swimming in the water, as memory holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct RoamingFish {
    /// What tells this fish from the others while it swims: its address in memory.
    pub id: usize,
    /// The model's name, such as `Cod_1234`.
    pub name: String,
    /// The rarity folder it swims in, such as `Rare`.
    pub rarity: String,
    /// The hitbox's world position in studs.
    pub position: [f32; 3],
}

/// The PULL button of the minigame as it is on screen right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pull {
    /// In GUI pixels.
    pub rect: Rect,
}

/// Where the harpoon gun is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gun {
    /// In the player's hand.
    Equipped,
    /// In this hotbar slot, counted from 1 on the left.
    InSlot(usize),
    /// Not in hand and not on the hotbar.
    Missing,
    /// It could not be read.
    Unknown,
}

/// The game as a hunt sees it. Rectangles are in GUI pixels.
pub trait HarpoonGame {
    /// The GUI viewport size, the space `view_matrix` projects into and the rectangles are in.
    fn viewport(&mut self) -> Option<(f32, f32)>;
    /// The camera's view-projection matrix, row by row.
    fn view_matrix(&mut self) -> Option<[f32; 16]>;
    fn roaming_fish(&mut self) -> Vec<RoamingFish>;
    fn gun(&mut self) -> Gun;
    /// The harpoon minigame is on screen.
    fn minigame_open(&mut self) -> bool;
    /// The live PULL button, or None while there is none. Never a template, a curse or a dark pull.
    fn pull(&mut self) -> Option<Pull>;
    /// How full the minigame's bar is, 0 to 1.
    fn progress(&mut self) -> Option<f32>;
    /// The colour of the harpoon crosshair's dot as red, green and blue from 0 to 1. The game paints it red
    /// while the fish under it is in range and white otherwise. None when it cannot be read.
    fn crosshair_color(&mut self) -> Option<[f32; 3]> {
        None
    }
    /// Where the player's character stands in the world, in studs. None when it cannot be read.
    fn player_position(&mut self) -> Option<[f32; 3]> {
        None
    }
}

/// What the crosshair's dot says about the fish under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    /// Red: the fish is in range.
    Red,
    /// White: no fish in range under the crosshair.
    White,
    /// Some other colour: the read is probably at the wrong place (a Roblox update may have moved it).
    Unknown,
}

impl Dot {
    /// Sorts a dot colour into red, white or something else.
    pub fn of(rgb: [f32; 3]) -> Dot {
        let [r, g, b] = rgb;
        if r > 0.8 && g < 0.5 && b < 0.5 {
            Dot::Red
        } else if r > 0.9 && g > 0.9 && b > 0.9 {
            Dot::White
        } else {
            Dot::Unknown
        }
    }

    fn word(self) -> &'static str {
        match self {
            Dot::Red => "red",
            Dot::White => "white",
            Dot::Unknown => "unknown",
        }
    }
}

/// The colour of a dot that was neither red nor white has been logged in this run of the app.
static ODD_DOT_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The straight-line distance between two world points, in studs.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Everything a hunt may touch.
pub struct Ports<'a> {
    pub game: &'a mut dyn HarpoonGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
}

/// What happened during a tick.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The harpoon was fired at this fish.
    Shot { fish: String },
    /// The shot opened no minigame.
    Missed,
    /// The bar filled up.
    Caught { fish: String, duration: Duration },
    /// The minigame ended without a full bar, or ran out of time.
    Lost { fish: String },
    /// Roblox left the front: nothing is sent until it is back.
    Paused,
    Resumed,
    /// The hunt ended by itself, for this reason.
    Stopped(String),
}

/// What the hunt is doing, for the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarpoonPhase {
    Off,
    Equipping,
    Seeking,
    Aiming,
    Shooting,
    Pulling,
    Resting,
    Paused,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HarpoonStatus {
    pub phase: HarpoonPhase,
    /// The fish being aimed at or pulled, as the model is named (such as `Cod_1234`).
    pub target: Option<String>,
    /// The last look found no fish to aim at.
    pub no_fish: bool,
    /// How the last minigame ended: Some(true) caught, Some(false) lost.
    pub last_result: Option<bool>,
    pub shots: u32,
    pub missed: u32,
    pub caught: u32,
    pub lost: u32,
    /// How full the PULL bar is while pulling, 0 to 1.
    pub progress: Option<f32>,
    /// When the gun's cooldown after a catch ends, while it runs.
    pub cooldown_until: Option<Instant>,
}

/// The two samples a fish's velocity is taken from.
struct Watch {
    older: Sample,
    newer: Sample,
}

/// How often a fish was missed, and until when it is left alone.
#[derive(Default)]
struct Misses {
    count: u32,
    skip_until: Option<Instant>,
}

/// The fish being hunted.
struct Target {
    id: usize,
    name: String,
    shot_at: Option<Instant>,
    /// How far the fish was from the player when it was picked, in studs. None when the player could not be read.
    distance: Option<f32>,
}

/// The farthest fish seen with a red dot and the nearest seen with a white one this hunt, in studs: where the
/// harpoon's real range lies in between.
#[derive(Default)]
struct RangeSeen {
    red_max: Option<f32>,
    white_min: Option<f32>,
}

/// The minigame in progress.
impl Minigame {
    fn new(now: Instant) -> Self {
        Minigame {
            since: now,
            glide: None,
            hover_at: None,
            presses: 0,
            last_press: None,
            seen_at: None,
            last_centre: None,
            last_size: 0.0,
            size_since: None,
            peak_size: 0.0,
            last_progress: 0.0,
            best_progress: 0.0,
            pull_seen_at: now,
        }
    }
}

struct Minigame {
    since: Instant,
    /// The slide to the PULL button now on screen: where the cursor started and when.
    glide: Option<(ScreenPoint, Instant)>,
    /// The cursor entered the PULL button now on screen at this time: the game turns its ring blue a moment later.
    hover_at: Option<Instant>,
    /// Clicks so far on the PULL button now on screen.
    presses: u32,
    /// When the button last went down on the PULL button now on screen.
    last_press: Option<Instant>,
    /// When the PULL button now on screen was first seen.
    seen_at: Option<Instant>,
    /// Where the PULL button's centre was at the last read, in GUI pixels.
    last_centre: Option<(f32, f32)>,
    /// The PULL button's size at the last read, in GUI pixels, and since when it has held that size.
    last_size: f32,
    size_since: Option<Instant>,
    /// The biggest PULL button seen this minigame, in GUI pixels: the screen's own full size.
    peak_size: f32,
    last_progress: f32,
    /// The fullest the bar has been this minigame.
    best_progress: f32,
    /// When a PULL button was last on screen.
    pull_seen_at: Instant,
}

enum Stage {
    /// Getting the harpoon gun into hand.
    Equip { last_try: Option<Instant>, tries: u32 },
    Seek,
    /// The cursor was put on the point; the button goes down at `press_at`.
    Aim { press_at: Instant },
    /// The harpoon is in the air.
    Shot { since: Instant },
    /// Proactive mode: waiting for a PULL minigame the player's own shot opens.
    Watch,
    Minigame(Minigame),
    /// `uncounted`: the minigame was left open by the stuck guard and has no result yet; it holds when that minigame
    /// first opened, so a fight picked up again keeps its cap.
    Rest { since: Instant, until: Instant, uncounted: Option<Instant> },
}

/// The game window in screen pixels, with the viewport GUI points are in.
#[derive(Clone, Copy)]
struct Frame {
    client: ClientRect,
    viewport: (f32, f32),
}

impl Frame {
    fn read(ports: &mut Ports) -> Option<Frame> {
        Some(Frame { client: ports.window.client_rect()?, viewport: ports.game.viewport()? })
    }

    /// The screen point of a GUI point, if it is inside the game window.
    fn point(self, gui: (f32, f32)) -> Option<ScreenPoint> {
        coords::gui_to_screen(gui, self.client, self.viewport).filter(|&point| coords::contains(self.client, point))
    }
}

/// One harpoon hunt, driven by `update` on every tick.
pub struct Hunter {
    settings: HarpoonSettings,
    running: bool,
    stage: Stage,
    /// When the button held by the last click comes up.
    down_until: Option<Instant>,
    /// Roblox was not in front at the last tick.
    paused: bool,
    target: Option<Target>,
    /// Where each fish in view was seen, by id.
    watched: HashMap<usize, Watch>,
    misses: HashMap<usize, Misses>,
    last_no_fish_log: Option<Instant>,
    /// The last look found no fish to aim at.
    no_fish: bool,
    last_result: Option<bool>,
    shots: u32,
    missed: u32,
    caught: u32,
    lost: u32,
    range: RangeSeen,
    /// Rarities `RARITIES` does not know that were already logged, so each is logged once.
    unknown_rarities: HashSet<String>,
    /// Proactive mode: the player aims and shoots; only a PULL minigame that opens is played.
    pull_only: bool,
}

impl Hunter {
    pub fn new(settings: HarpoonSettings) -> Self {
        Hunter {
            settings,
            running: false,
            stage: Stage::Equip { last_try: None, tries: 0 },
            down_until: None,
            paused: false,
            target: None,
            watched: HashMap::new(),
            misses: HashMap::new(),
            last_no_fish_log: None,
            no_fish: false,
            last_result: None,
            shots: 0,
            missed: 0,
            caught: 0,
            lost: 0,
            range: RangeSeen::default(),
            unknown_rarities: HashSet::new(),
            pull_only: false,
        }
    }

    /// Proactive mode: nothing is equipped, aimed or shot. The hunt waits for a PULL minigame the player's own
    /// shot opened, plays it, and waits again.
    pub fn start_pull_only(&mut self) {
        self.start();
        self.pull_only = true;
        self.stage = Stage::Watch;
    }

    /// A PULL minigame is being played, or the rest after one.
    pub fn in_fight(&self) -> bool {
        self.running && matches!(self.stage, Stage::Minigame(_) | Stage::Rest { .. })
    }

    /// Begins a hunt from the start: the harpoon gun is equipped first. The counts start again.
    pub fn start(&mut self) {
        let unknown_rarities = mem::take(&mut self.unknown_rarities);
        *self = Hunter::new(self.settings.clone());
        self.unknown_rarities = unknown_rarities;
        self.running = true;
    }

    /// Ends the hunt and lets the mouse button go if it is down.
    pub fn stop(&mut self, ports: &mut Ports) -> Result<(), InputError> {
        self.running = false;
        self.log_range();
        self.release(ports)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn status(&self) -> HarpoonStatus {
        let phase = match (&self.stage, self.running) {
            (_, false) => HarpoonPhase::Off,
            _ if self.paused => HarpoonPhase::Paused,
            (Stage::Equip { .. }, _) => HarpoonPhase::Equipping,
            (Stage::Seek | Stage::Watch, _) => HarpoonPhase::Seeking,
            (Stage::Aim { .. }, _) => HarpoonPhase::Aiming,
            (Stage::Shot { .. }, _) => HarpoonPhase::Shooting,
            (Stage::Minigame(_), _) => HarpoonPhase::Pulling,
            (Stage::Rest { .. }, _) => HarpoonPhase::Resting,
        };
        let progress = match &self.stage {
            Stage::Minigame(game) => Some(game.last_progress),
            _ => None,
        };
        let cooldown_until = match self.stage {
            Stage::Rest { until, .. } if self.running => Some(until),
            _ => None,
        };
        HarpoonStatus {
            phase,
            target: self.target.as_ref().map(|target| target.name.clone()),
            no_fish: self.no_fish,
            last_result: self.last_result,
            shots: self.shots,
            missed: self.missed,
            caught: self.caught,
            lost: self.lost,
            progress,
            cooldown_until,
        }
    }

    /// One tick of the hunt. Nothing happens unless it is running.
    pub fn update(&mut self, now: Instant, ports: &mut Ports) -> Vec<Event> {
        let mut events = Vec::new();
        if !self.running {
            return events;
        }
        if let Err(error) = self.step(now, ports, &mut events) {
            let _ = self.release(ports);
            self.halt(error.to_string(), &mut events);
        }
        events
    }

    fn halt(&mut self, reason: String, events: &mut Vec<Event>) {
        self.running = false;
        log::info!("harpoon stopped: {reason}");
        self.log_range();
        events.push(Event::Stopped(reason));
    }

    /// Logs, once, the farthest red dot and the nearest white dot this hunt saw, to learn the harpoon's range.
    fn log_range(&mut self) {
        let RangeSeen { red_max, white_min } = mem::take(&mut self.range);
        if red_max.is_some() || white_min.is_some() {
            let studs = |value: Option<f32>| value.map_or_else(|| "none".to_string(), |d| format!("{d:.1} studs"));
            log::info!("harpoon range this hunt: farthest red dot {}, nearest white dot {}", studs(red_max), studs(white_min));
        }
    }

    /// Lets the button go if it is held.
    fn release(&mut self, ports: &mut Ports) -> Result<(), InputError> {
        if self.down_until.take().is_some() {
            ports.input.mouse_left_up()?;
        }
        Ok(())
    }

    fn step(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>) -> Result<(), InputError> {
        if !ports.window.is_foreground() {
            self.release(ports)?;
            if !self.paused {
                self.paused = true;
                events.push(Event::Paused);
            }
            return Ok(());
        }
        if self.paused {
            self.paused = false;
            events.push(Event::Resumed);
            if matches!(self.stage, Stage::Aim { .. }) {
                self.stage = Stage::Seek;
            }
        }
        if let Some(until) = self.down_until {
            if now < until {
                return Ok(());
            }
            self.release(ports)?;
        }
        let mut stage = mem::replace(&mut self.stage, Stage::Seek);
        if self.pull_only && matches!(stage, Stage::Equip { .. } | Stage::Seek | Stage::Aim { .. } | Stage::Shot { .. }) {
            stage = Stage::Watch;
        }
        self.stage = match stage {
            Stage::Watch => {
                if ports.game.minigame_open() {
                    log::info!("harpoon: a minigame opened after your shot, taking it over");
                    Stage::Minigame(Minigame::new(now))
                } else {
                    Stage::Watch
                }
            }
            Stage::Equip { last_try, tries } => self.equip(now, ports, events, last_try, tries)?,
            Stage::Seek => self.seek(now, ports)?,
            Stage::Aim { press_at } => self.aim(now, ports, events, press_at)?,
            Stage::Shot { since } => self.shot(now, ports, events, since),
            Stage::Minigame(minigame) => self.minigame(now, ports, events, minigame)?,
            Stage::Rest { since, until, uncounted } => self.rest(now, ports, events, since, until, uncounted),
        };
        Ok(())
    }

    fn equip(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>, last_try: Option<Instant>, tries: u32) -> Result<Stage, InputError> {
        if ports.game.minigame_open() {
            // A fight already on screen is played first: a slot key now could swap the gun out and lose the fish.
            log::info!("harpoon: a minigame is already on screen, taking it over");
            return Ok(Stage::Minigame(Minigame::new(now)));
        }
        let gun = ports.game.gun();
        if gun == Gun::Equipped {
            return Ok(Stage::Seek);
        }
        if last_try.is_some_and(|at| now.saturating_duration_since(at) < EQUIP_WAIT) {
            return Ok(Stage::Equip { last_try, tries });
        }
        if tries >= EQUIP_TRIES {
            self.halt("no harpoon gun found".to_string(), events);
            return Ok(Stage::Equip { last_try, tries });
        }
        if let Gun::InSlot(slot) = gun
            && let Some(key) = Key::digit(slot)
        {
            ports.input.tap_key(key)?;
        }
        Ok(Stage::Equip { last_try: Some(now), tries: tries + 1 })
    }

    /// Notes where every fish in view is now and forgets the ones that are gone.
    fn watch(&mut self, now: Instant, fish: &[RoamingFish]) {
        self.watched.retain(|id, _| fish.iter().any(|f| f.id == *id));
        for f in fish {
            let sample = Sample { position: f.position, at: now };
            match self.watched.get_mut(&f.id) {
                Some(watch) => {
                    if watch.newer.at.saturating_duration_since(watch.older.at) >= WATCH_SPAN {
                        watch.older = watch.newer;
                    }
                    watch.newer = sample;
                }
                None => {
                    // A fish the bestiary list lacks is offered in the Shoot first suggestions.
                    fishnames::learn(&f.name);
                    self.watched.insert(f.id, Watch { older: sample, newer: sample });
                }
            }
        }
    }

    fn skipped(&self, id: usize, now: Instant) -> bool {
        self.misses.get(&id).and_then(|misses| misses.skip_until).is_some_and(|until| now < until)
    }

    fn seek(&mut self, now: Instant, ports: &mut Ports) -> Result<Stage, InputError> {
        if ports.game.minigame_open() {
            // A hit whose minigame opened after the shot was counted as a miss: play it, never shoot into it.
            log::info!("harpoon: a minigame opened late, playing it");
            return Ok(Stage::Minigame(Minigame::new(now)));
        }
        // Only the harpoon gun in hand may shoot: a rod (or a hand that cannot be read) never gets a click.
        match ports.game.gun() {
            Gun::Equipped => {}
            Gun::InSlot(_) | Gun::Missing => return Ok(Stage::Equip { last_try: None, tries: 0 }),
            Gun::Unknown => return Ok(Stage::Seek),
        }
        let (Some(frame), Some(matrix)) = (Frame::read(ports), ports.game.view_matrix()) else {
            return Ok(Stage::Seek);
        };
        let settings = self.settings.clone();
        let roaming = ports.game.roaming_fish();
        let roaming_count = roaming.len();
        let fish: Vec<RoamingFish> = roaming.into_iter().filter(|fish| !settings.skips(&fish.rarity)).collect();
        self.watch(now, &fish);
        let player = ports.game.player_position().filter(|position| position.iter().all(|value| value.is_finite()));
        let mut points = Vec::new();
        let mut owners = Vec::new();
        let mut distances = Vec::new();
        // A Shoot first fish that just came into view and is still being watched.
        let mut listed_new = false;
        for f in &fish {
            let Some(watch) = self.watched.get(&f.id).filter(|_| !self.skipped(f.id, now)) else { continue };
            if watch.newer.at.saturating_duration_since(watch.older.at) < WATCH_MIN {
                listed_new |= fishnames::is_listed(&f.name, &settings.priority);
                continue;
            }
            let ahead = project::lead(watch.older, watch.newer, self.settings.lead);
            let point = project::project(&matrix, ahead, frame.viewport);
            // A fish under another window (this app's own, say) is left: a click there would take the focus.
            if let Some(point) = point.filter(|point| frame.point(*point).is_some_and(|screen| ports.window.shows_game_at(screen))) {
                points.push(point);
                owners.push(f);
                distances.extend(player.map(|player| distance(player, f.position)));
            }
        }
        // Fish on the Shoot first list go before every other: when any is in view, only they are picked from.
        // One out of range was skipped above for a while, so the rest are tried.
        let listed: Vec<bool> = owners.iter().map(|f| fishnames::is_listed(&f.name, &settings.priority)).collect();
        let first = listed.contains(&true);
        if listed_new && !first {
            // Another fish is not shot while a listed one is about to be ready.
            return Ok(Stage::Seek);
        }
        if first {
            points = keep_listed(points, &listed);
            owners = keep_listed(owners, &listed);
            distances = keep_listed(distances, &listed);
        }
        // The nearest fish is the likeliest in range; without the player's place, the one nearest the centre.
        // The Rarest target takes the rarest fish first and breaks ties the same way.
        let (index, rule) = match (settings.target, player) {
            (HarpoonTarget::Rarest, _) => {
                for f in &owners {
                    if !known_rarity(&f.rarity) && self.unknown_rarities.insert(f.rarity.trim().to_lowercase()) {
                        log::info!("harpoon: rarity {:?} is not in the list, the Rarest target ranks it above every known one", f.rarity);
                    }
                }
                let ranks: Vec<usize> = owners.iter().map(|f| rarity_rank(&f.rarity)).collect();
                (project::pick_rarest(&points, &ranks, &distances, frame.viewport), "rarest, then nearest")
            }
            (HarpoonTarget::Nearest, Some(_)) => (project::pick_nearest(&points, &distances, frame.viewport), "nearest the player"),
            (HarpoonTarget::Nearest, None) => (project::pick(&points, frame.viewport), "nearest the centre"),
        };
        let rule = if first { format!("{rule} on the Shoot first list") } else { rule.to_string() };
        let aimed = index.and_then(|index| frame.point(points[index]).map(|screen| (index, owners[index], screen)));
        self.no_fish = aimed.is_none();
        log::debug!(
            target: crate::applog::TRACE_TARGET,
            "harpoon seek: {roaming_count} roaming, {} after the rarity filter, {} on screen and watched long enough, lead {} ms",
            fish.len(),
            points.len(),
            settings.lead.as_millis()
        );
        let Some((index, chosen, screen)) = aimed else {
            if self.last_no_fish_log.is_none_or(|at| now.saturating_duration_since(at) >= NO_FISH_LOG_GAP) {
                self.last_no_fish_log = Some(now);
                log::info!("harpoon: no fish to aim at ({} roaming)", fish.len());
            }
            return Ok(Stage::Seek);
        };
        let chosen_distance = distances.get(index).copied();
        log::debug!(
            "harpoon seek: chose {} (id {:#x}, {}) by {rule} at {:?} on screen {screen:?}, {} from the player, lead {} ms",
            chosen.name,
            chosen.id,
            chosen.rarity,
            chosen.position,
            chosen_distance.map_or_else(|| "unknown distance".to_string(), |d| format!("{d:.1} studs")),
            settings.lead.as_millis()
        );
        ports.input.move_cursor(screen)?;
        self.target = Some(Target { id: chosen.id, name: chosen.name.clone(), shot_at: None, distance: chosen_distance });
        Ok(Stage::Aim { press_at: now + AIM_SETTLE })
    }

    fn aim(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>, press_at: Instant) -> Result<Stage, InputError> {
        if now < press_at {
            return Ok(Stage::Aim { press_at });
        }
        let on_screen = match (ports.window.client_rect(), ports.window.cursor()) {
            (Some(client), Some(cursor)) => coords::contains(client, cursor),
            _ => false,
        };
        let Some((target_id, target_name, target_distance)) =
            self.target.as_ref().filter(|_| on_screen).map(|target| (target.id, target.name.clone(), target.distance))
        else {
            log::debug!("harpoon aim: no shot, the cursor is outside the game window or there is no target");
            return Ok(Stage::Seek);
        };
        // The hand is read again right before the press: the player may have switched to the rod while it aimed.
        if ports.game.gun() != Gun::Equipped {
            log::info!("harpoon: the harpoon gun is not in hand, no shot");
            return Ok(Stage::Seek);
        }
        // The crosshair's dot turns red over a fish in range. A white dot gets a few frames to turn red; one that
        // stays white means the fish is too far, so it is left for a while. A dot that cannot be read, or reads
        // as neither colour, never holds the shot back.
        let colour = ports.game.crosshair_color();
        let dot = colour.map(Dot::of);
        if dot == Some(Dot::White) && now.saturating_duration_since(press_at) < DOT_WAIT {
            return Ok(Stage::Aim { press_at });
        }
        let studs = target_distance.map_or_else(|| "unknown distance".to_string(), |d| format!("{d:.1} studs"));
        log::debug!(
            target: crate::applog::TRACE_TARGET,
            "harpoon range: {target_name} at {studs}, dot {}",
            dot.map_or("unreadable", Dot::word)
        );
        if let (Some(dot), Some(d)) = (dot, target_distance) {
            match dot {
                Dot::Red => self.range.red_max = Some(self.range.red_max.map_or(d, |max| max.max(d))),
                Dot::White => self.range.white_min = Some(self.range.white_min.map_or(d, |min| min.min(d))),
                Dot::Unknown => {}
            }
        }
        if let (Some(Dot::Unknown), Some(rgb)) = (dot, colour)
            && !ODD_DOT_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            log::info!("harpoon: the crosshair dot reads as {rgb:?}, neither red nor white; shooting anyway (its place in memory may have moved)");
        }
        if dot == Some(Dot::White) {
            log::debug!("harpoon: {target_name} is out of range (white dot), left alone for {} s", OUT_OF_RANGE_FOR.as_secs());
            self.misses.entry(target_id).or_default().skip_until = Some(now + OUT_OF_RANGE_FOR);
            self.target = None;
            return Ok(Stage::Seek);
        }
        if let Some(cursor) = ports.window.cursor() {
            ports.input.move_cursor(ScreenPoint { x: cursor.x + 1, y: cursor.y })?;
        }
        log::debug!("harpoon shot: firing at {target_name} with the cursor at {:?}", ports.window.cursor());
        ports.input.mouse_left_down()?;
        self.down_until = Some(now + CLICK_HOLD);
        if let Some(target) = self.target.as_mut() {
            target.shot_at = Some(now);
        }
        self.shots += 1;
        events.push(Event::Shot { fish: target_name });
        Ok(Stage::Shot { since: now })
    }

    fn shot(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>, since: Instant) -> Stage {
        if ports.game.minigame_open() {
            if let Some(target) = &self.target {
                self.misses.remove(&target.id);
            }
            log::info!("harpoon: the minigame opened {} ms after the shot", now.saturating_duration_since(since).as_millis());
            return Stage::Minigame(Minigame::new(now));
        }
        if now.saturating_duration_since(since) < HIT_WAIT {
            return Stage::Shot { since };
        }
        self.missed += 1;
        events.push(Event::Missed);
        if let Some(target) = &self.target {
            let misses = self.misses.entry(target.id).or_default();
            misses.count += 1;
            log::debug!("harpoon miss: {} (id {:#x}) missed {} time(s) in a row", target.name, target.id, misses.count);
            if misses.count >= MISS_SKIP {
                log::debug!("harpoon skip: {} is left alone for {} s", target.name, MISS_SKIP_FOR.as_secs());
                misses.count = 0;
                misses.skip_until = Some(now + MISS_SKIP_FOR);
            }
        }
        Stage::Seek
    }

    fn minigame(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>, mut game: Minigame) -> Result<Stage, InputError> {
        let open = ports.game.minigame_open();
        if let Some(progress) = ports.game.progress() {
            game.last_progress = progress.clamp(0.0, 1.0);
            game.best_progress = game.best_progress.max(game.last_progress);
        }
        let name = self.target.as_ref().map(|target| target.name.clone()).unwrap_or_else(|| TAKEN_OVER.to_string());
        let ended = if !open {
            Some(game.last_progress >= PROGRESS_WON || game.best_progress >= PROGRESS_FULL)
        } else if now.saturating_duration_since(game.since) >= MINIGAME_CAP {
            // Never picked up again: a PULL that cannot be clicked would otherwise loop forever.
            log::info!("harpoon: the minigame ran past {} s, counted as lost", MINIGAME_CAP.as_secs());
            Some(false)
        } else if now.saturating_duration_since(game.pull_seen_at) >= MINIGAME_STUCK {
            // Still open: its result waits for it to close, or for the fight to be picked up again, so the fish
            // gets one result.
            log::info!("harpoon: the minigame shows no PULL button, resting until it closes");
            return Ok(Stage::Rest { since: now, until: now + self.settings.rest, uncounted: Some(game.since) });
        } else {
            None
        };
        if let Some(won) = ended {
            if won {
                let shot_at = self.target.as_ref().and_then(|target| target.shot_at).unwrap_or(game.since);
                self.caught += 1;
                self.last_result = Some(true);
                events.push(Event::Caught { fish: name, duration: now.saturating_duration_since(shot_at) });
            } else {
                self.count_lost(events);
            }
            return Ok(Stage::Rest { since: now, until: now + self.settings.rest, uncounted: None });
        }
        self.pull(now, ports, &mut game)?;
        Ok(Stage::Minigame(game))
    }

    /// Plays PULL the way a player does: the cursor jumps to just outside the button, enters it on the next tick
    /// (the ring turns blue), clicks once when the ring is blue. A button still there `PULL_RETRY` after its click lost the
    /// click and gets another.
    fn pull(&mut self, now: Instant, ports: &mut Ports, game: &mut Minigame) -> Result<(), InputError> {
        let Some(pull) = ports.game.pull() else {
            log::debug!(target: crate::applog::TRACE_TARGET, "harpoon minigame: no PULL button on screen, waiting");
            game.glide = None;
            game.hover_at = None;
            game.last_press = None;
            game.last_centre = None;
            game.last_size = 0.0;
            game.size_since = None;
            return Ok(());
        };
        game.pull_seen_at = now;
        let size = pull.rect.w.max(pull.rect.h);
        let centre = (pull.rect.x + pull.rect.w / 2.0, pull.rect.y + pull.rect.h / 2.0);
        let jumped = game.last_centre.is_some_and(|last| (centre.0 - last.0).hypot(centre.1 - last.1) > PULL_JUMP_PX);
        let full = if game.peak_size > 0.0 { game.peak_size } else { PULL_MAX_PX };
        if jumped || (size - game.last_size).abs() > 0.5 {
            game.size_since = Some(now);
        }
        game.last_size = size;
        let grown = size >= PULL_MIN_PX && game.size_since.is_some_and(|since| now.saturating_duration_since(since) >= PULL_STABLE);
        if grown {
            game.peak_size = game.peak_size.max(size);
        }
        if size < PULL_GONE * full || jumped || game.last_centre.is_none() {
            log::debug!("harpoon: pull at ({:.0}, {:.0}) size {size:.0}", centre.0, centre.1);
            game.glide = None;
            game.hover_at = None;
            game.presses = 0;
            game.last_press = None;
            game.seen_at = Some(now);
        }
        game.last_centre = Some(centre);
        log::debug!(
            target: crate::applog::TRACE_TARGET,
            "harpoon minigame: PULL rect {:.0},{:.0} {:.0}x{:.0}, size {size:.0} of {full:.0}, grown {grown}, jumped {jumped}, presses {}",
            pull.rect.x,
            pull.rect.y,
            pull.rect.w,
            pull.rect.h,
            game.presses
        );
        if (size < PULL_READY * full && !grown) || size < PULL_MIN_PX || self.down_until.is_some() {
            log::debug!(target: crate::applog::TRACE_TARGET, "harpoon minigame: waiting, the button is still growing or too small, or the last click is held");
            return Ok(());
        }
        let Some(frame) = Frame::read(ports) else { return Ok(()) };
        let (Some(screen), Some(edge)) = (frame.point(centre), frame.point((centre.0 + size / 2.0, centre.1))) else {
            return Ok(());
        };
        if !ports.window.shows_game_at(screen) {
            // Under another window (this app's own, say): a click there would take the focus from Roblox.
            log::debug!(target: crate::applog::TRACE_TARGET, "harpoon minigame: skipped, the button at {screen:?} is under another window");
            game.glide = None;
            game.hover_at = None;
            return Ok(());
        }
        if game.hover_at.is_none() || game.glide.is_some() {
            // Slide from where the cursor is onto the button; the moment it crosses the edge is when it entered.
            let radius = (edge.x - screen.x).abs() as f32;
            let (from, start) = match game.glide {
                Some(glide) => glide,
                None => {
                    let glide = (ports.window.cursor().unwrap_or(screen), now);
                    game.glide = Some(glide);
                    glide
                }
            };
            // The first step already counts one tick of the slide, so the cursor leaves at once.
            let elapsed = now.saturating_duration_since(start) + crate::worker::TICK;
            let travel = self.settings.travel;
            let t = if travel.is_zero() { 1.0 } else { (elapsed.as_secs_f32() / travel.as_secs_f32()).min(1.0) };
            let eased = 1.0 - (1.0 - t).powi(3);
            let at = |a: i32, b: i32| a + ((b - a) as f32 * eased).round() as i32;
            let point = ScreenPoint { x: at(from.x, screen.x), y: at(from.y, screen.y) };
            ports.input.move_cursor(point)?;
            let inside = ((point.x - screen.x) as f32).hypot((point.y - screen.y) as f32) < radius;
            if inside && game.hover_at.is_none() {
                game.hover_at = Some(now);
            }
            log::debug!(target: crate::applog::TRACE_TARGET, "harpoon minigame: sliding the cursor to {point:?}, inside the button {inside}, step {t:.2}");
            if t < 1.0 {
                return Ok(());
            }
            game.glide = None;
            game.hover_at.get_or_insert(now);
        }
        let Some(hover_at) = game.hover_at else { return Ok(()) };
        // Stay on the button as it drifts.
        ports.input.move_cursor(screen)?;
        let due = match game.last_press {
            None => now.saturating_duration_since(hover_at) >= PULL_BLUE_WAIT,
            Some(last) => now.saturating_duration_since(last) >= PULL_RETRY,
        };
        log::debug!(target: crate::applog::TRACE_TARGET, "harpoon minigame: on the button, press due {due}, last press {:?}", game.last_press);
        if due {
            ports.input.mouse_left_down()?;
            self.down_until = Some(now + PULL_HOLD);
            if game.last_press.is_none() {
                let waited = game.seen_at.map_or(0, |at| now.saturating_duration_since(at).as_millis());
                log::debug!("harpoon: pull pressed {waited} ms after it showed, size {size:.0}");
            }
            game.presses += 1;
            game.last_press = Some(now);
        }
        Ok(())
    }

    fn count_lost(&mut self, events: &mut Vec<Event>) {
        let name = self.target.as_ref().map(|target| target.name.clone()).unwrap_or_else(|| TAKEN_OVER.to_string());
        self.lost += 1;
        self.last_result = Some(false);
        events.push(Event::Lost { fish: name });
    }

    fn rest(&mut self, now: Instant, ports: &mut Ports, events: &mut Vec<Event>, since: Instant, until: Instant, uncounted: Option<Instant>) -> Stage {
        if now < until {
            return Stage::Rest { since, until, uncounted };
        }
        if ports.game.minigame_open() {
            if let Some(opened) = uncounted
                && ports.game.pull().is_some()
            {
                // Never sit and watch a live minigame: buttons left alone drain the bar. The fight keeps the time
                // it first opened, so the cap still bounds it.
                log::info!("harpoon: the minigame is still showing PULL buttons, playing it again");
                return Stage::Minigame(Minigame { since: opened, ..Minigame::new(now) });
            }
            if now.saturating_duration_since(since) >= REST_STUCK {
                if uncounted.is_some() {
                    self.count_lost(events);
                }
                self.halt("the minigame will not close".to_string(), events);
            }
            return Stage::Rest { since, until, uncounted };
        }
        if uncounted.is_some() {
            self.count_lost(events);
        }
        Stage::Seek
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The fake game is one screen of this size. GUI and screen pixels are the same.
    const VIEW: f32 = 1000.0;
    /// Every fish swims at this depth, so a fish at (x, y) studs is at (500 + 50 x, 500 - 50 y) pixels.
    const DEPTH: f32 = 10.0;
    const TICK_MS: u64 = 10;
    /// The PULL button shows for this long out of every `PULL_CYCLE_MS`, at one of two places.
    const PULL_SHOWN_MS: u64 = 200;
    const PULL_CYCLE_MS: u64 = 400;
    const PULL_SPOTS: [(f32, f32); 2] = [(300.0, 300.0), (700.0, 300.0)];

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Sent {
        Move(i32, i32),
        Down,
        Up,
        Tap(Key),
    }

    /// How the fake crosshair dot is coloured.
    enum DotMode {
        /// It cannot be read, as when the game has no crosshair: shots go on as before.
        Unreadable,
        /// Always this colour.
        Fixed([f32; 3]),
        /// Red over a fish (within 30 px of the cursor) that is not on this list, white otherwise.
        OutOfRange(Vec<usize>),
    }

    const RED: [f32; 3] = [1.0, 0.251, 0.251];
    const WHITE: [f32; 3] = [1.0, 1.0, 1.0];

    struct FakeFish {
        id: usize,
        name: &'static str,
        rarity: &'static str,
        position: [f32; 3],
        /// Studs per second.
        velocity: [f32; 3],
    }

    struct World {
        now_ms: u64,
        foreground: bool,
        gun: Gun,
        /// Pressing the key of the slot puts the harpoon in hand.
        key_equips: bool,
        fish: Vec<FakeFish>,
        cursor: (i32, i32),
        sent: Vec<Sent>,
        refuses: bool,
        /// A click this close to a fish, in pixels, opens the minigame. Negative: every shot misses.
        hit_radius: f32,
        /// The minigame opens this long after a hit.
        open_delay_ms: u64,
        opens_at: Option<u64>,
        /// A full bar stays on screen this long before the minigame closes, like the game's "MAX!".
        closes_at: Option<u64>,
        minigame: bool,
        opened_ms: u64,
        pull_size: f32,
        /// The PULL button grows to its size in this long after it shows, one game frame (16 ms) at a time.
        pull_grow_ms: u64,
        /// The smallest PULL button a click landed on.
        smallest_clicked: Option<f32>,
        /// How much one click on the PULL button fills the bar.
        pull_gain: f32,
        progress: f32,
        pull_clicks: u32,
        appearances: u32,
        /// Where the cursor was at each harpoon click.
        harpoon_clicks: Vec<(i32, i32)>,
        /// Where the first fish was in pixels at the last move, for the lead test.
        fish_at_move: Option<(f32, f32)>,
        down: bool,
        /// Where the player stands, in studs. None: it cannot be read.
        player: Option<[f32; 3]>,
        dot: DotMode,
        /// No PULL button ever shows.
        hide_pull: bool,
    }

    impl World {
        fn new() -> Self {
            World {
                now_ms: 0,
                foreground: true,
                gun: Gun::Equipped,
                key_equips: true,
                fish: Vec::new(),
                cursor: (0, 0),
                sent: Vec::new(),
                refuses: false,
                hit_radius: -1.0,
                open_delay_ms: 300,
                opens_at: None,
                closes_at: None,
                minigame: false,
                opened_ms: 0,
                pull_size: 150.0,
                pull_grow_ms: 0,
                smallest_clicked: None,
                pull_gain: 0.25,
                progress: 0.0,
                pull_clicks: 0,
                appearances: 0,
                harpoon_clicks: Vec::new(),
                fish_at_move: None,
                down: false,
                player: None,
                dot: DotMode::Unreadable,
                hide_pull: false,
            }
        }

        fn pixel(position: [f32; 3]) -> (f32, f32) {
            (500.0 + 50.0 * position[0], 500.0 - 50.0 * position[1])
        }

        /// The place of the PULL button right now, as (centre, size), if it is showing.
        fn pull_now(&self) -> Option<((f32, f32), f32)> {
            if !self.minigame || self.hide_pull {
                return None;
            }
            let since = self.now_ms - self.opened_ms;
            let showing = since % PULL_CYCLE_MS < PULL_SHOWN_MS;
            let frame_ms = (since % PULL_CYCLE_MS) / 16 * 16;
            let size = if frame_ms >= self.pull_grow_ms { self.pull_size } else { self.pull_size * (frame_ms + 16) as f32 / (self.pull_grow_ms + 16) as f32 };
            showing.then(|| (PULL_SPOTS[(since / PULL_CYCLE_MS) as usize % 2], size))
        }

        /// Moves the clock on: the fish swim, a hit opens the minigame, a full bar closes it.
        fn advance(&mut self, now_ms: u64) {
            let seconds = (now_ms - self.now_ms) as f32 / 1000.0;
            self.now_ms = now_ms;
            for fish in &mut self.fish {
                for axis in 0..3 {
                    fish.position[axis] += fish.velocity[axis] * seconds;
                }
            }
            if self.opens_at.is_some_and(|at| now_ms >= at) {
                self.opens_at = None;
                self.minigame = true;
                self.opened_ms = now_ms;
                self.progress = 0.0;
            }
            if self.minigame && self.progress >= 1.0 && self.closes_at.is_none() {
                self.closes_at = Some(now_ms + 300);
            }
            if self.closes_at.is_some_and(|at| now_ms >= at) {
                self.closes_at = None;
                self.minigame = false;
            }
            if self.minigame {
                let since = now_ms - self.opened_ms;
                if since % PULL_CYCLE_MS < PULL_SHOWN_MS {
                    self.appearances = self.appearances.max((since / PULL_CYCLE_MS) as u32 + 1);
                }
            }
        }

        fn click(&mut self) {
            self.down = true;
            let cursor = (self.cursor.0 as f32, self.cursor.1 as f32);
            if let Some((centre, size)) = self.pull_now() {
                if (cursor.0 - centre.0).abs() <= size / 2.0 && (cursor.1 - centre.1).abs() <= size / 2.0 {
                    self.pull_clicks += 1;
                    self.smallest_clicked = Some(self.smallest_clicked.map_or(size, |smallest| smallest.min(size)));
                    self.progress = (self.progress + self.pull_gain).min(1.0);
                }
                return;
            }
            if self.minigame {
                return;
            }
            self.harpoon_clicks.push(self.cursor);
            let hit = self.fish.iter().any(|fish| {
                let (x, y) = World::pixel(fish.position);
                (x - cursor.0).hypot(y - cursor.1) <= self.hit_radius
            });
            if hit {
                self.opens_at = Some(self.now_ms + self.open_delay_ms);
            }
        }
    }

    type Shared = Rc<RefCell<World>>;

    struct FakeGame(Shared);
    struct FakeWindow(Shared);
    struct FakePad(Shared);

    impl HarpoonGame for FakeGame {
        fn viewport(&mut self) -> Option<(f32, f32)> {
            Some((VIEW, VIEW))
        }

        fn view_matrix(&mut self) -> Option<[f32; 16]> {
            let mut m = [0.0; 16];
            m[0] = 1.0;
            m[5] = 1.0;
            m[15] = DEPTH;
            Some(m)
        }

        fn roaming_fish(&mut self) -> Vec<RoamingFish> {
            let world = self.0.borrow();
            world.fish.iter().map(|f| RoamingFish { id: f.id, name: f.name.to_string(), rarity: f.rarity.to_string(), position: f.position }).collect()
        }

        fn gun(&mut self) -> Gun {
            self.0.borrow().gun
        }

        fn minigame_open(&mut self) -> bool {
            self.0.borrow().minigame
        }

        fn pull(&mut self) -> Option<Pull> {
            let world = self.0.borrow();
            world.pull_now().map(|((x, y), size)| Pull { rect: Rect { x: x - size / 2.0, y: y - size / 2.0, w: size, h: size } })
        }

        fn progress(&mut self) -> Option<f32> {
            let world = self.0.borrow();
            world.minigame.then_some(world.progress)
        }

        fn crosshair_color(&mut self) -> Option<[f32; 3]> {
            let world = self.0.borrow();
            match &world.dot {
                DotMode::Unreadable => None,
                DotMode::Fixed(rgb) => Some(*rgb),
                DotMode::OutOfRange(far) => {
                    let cursor = (world.cursor.0 as f32, world.cursor.1 as f32);
                    let under = world.fish.iter().find(|fish| {
                        let (x, y) = World::pixel(fish.position);
                        (x - cursor.0).hypot(y - cursor.1) <= 30.0
                    });
                    Some(if under.is_some_and(|fish| !far.contains(&fish.id)) { RED } else { WHITE })
                }
            }
        }

        fn player_position(&mut self) -> Option<[f32; 3]> {
            self.0.borrow().player
        }
    }

    impl GameWindow for FakeWindow {
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: VIEW as i32, h: VIEW as i32 })
        }

        fn is_foreground(&self) -> bool {
            self.0.borrow().foreground
        }

        fn cursor(&self) -> Option<ScreenPoint> {
            let cursor = self.0.borrow().cursor;
            Some(ScreenPoint { x: cursor.0, y: cursor.1 })
        }
    }

    impl InputSink for FakePad {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            if world.refuses {
                return Err(InputError::Refused(5));
            }
            world.sent.push(Sent::Down);
            world.click();
            Ok(())
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Up);
            world.down = false;
            Ok(())
        }

        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.sent.push(Sent::Tap(key));
            if let Gun::InSlot(slot) = world.gun
                && world.key_equips
                && Key::digit(slot) == Some(key)
            {
                world.gun = Gun::Equipped;
            }
            Ok(())
        }

        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            let mut world = self.0.borrow_mut();
            world.cursor = (to.x, to.y);
            world.sent.push(Sent::Move(to.x, to.y));
            if world.fish_at_move.is_none() {
                world.fish_at_move = world.fish.first().map(|fish| World::pixel(fish.position));
            }
            Ok(())
        }
    }

    struct Rig {
        world: Shared,
        game: FakeGame,
        window: FakeWindow,
        pad: FakePad,
        hunter: Hunter,
        base: Instant,
        events: Vec<Event>,
    }

    impl Rig {
        fn new(setup: impl FnOnce(&mut World)) -> Self {
            let mut world = World::new();
            setup(&mut world);
            let world = Rc::new(RefCell::new(world));
            let mut hunter = Hunter::new(HarpoonSettings::default());
            hunter.start();
            Rig {
                game: FakeGame(Rc::clone(&world)),
                window: FakeWindow(Rc::clone(&world)),
                pad: FakePad(Rc::clone(&world)),
                world,
                hunter,
                base: Instant::now(),
                events: Vec::new(),
            }
        }

        /// One tick, `TICK_MS` on.
        fn tick(&mut self) {
            let now_ms = self.world.borrow().now_ms + TICK_MS;
            self.world.borrow_mut().advance(now_ms);
            let mut ports = Ports { game: &mut self.game, window: &self.window, input: &mut self.pad };
            let events = self.hunter.update(self.base + Duration::from_millis(now_ms), &mut ports);
            self.events.extend(events);
        }

        fn run_ms(&mut self, millis: u64) {
            for _ in 0..millis / TICK_MS {
                self.tick();
            }
        }

        fn sent(&self) -> Vec<Sent> {
            self.world.borrow().sent.clone()
        }

        fn count(&self, wanted: Sent) -> usize {
            self.world.borrow().sent.iter().filter(|&&sent| sent == wanted).count()
        }

        fn shots(&self) -> Vec<String> {
            self.events.iter().filter_map(|event| if let Event::Shot { fish } = event { Some(fish.clone()) } else { None }).collect()
        }
    }

    fn fish(id: usize, name: &'static str, x: f32, y: f32, velocity_x: f32) -> FakeFish {
        FakeFish { id, name, rarity: "Common", position: [x, y, DEPTH], velocity: [velocity_x, 0.0, 0.0] }
    }

    /// A rig with one still fish dead ahead that the first shot hits.
    fn hunting() -> Rig {
        Rig::new(|world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.hit_radius = 30.0;
        })
    }

    #[test]
    fn a_skipped_rarity_is_never_shot_and_the_others_are() {
        let mut rig = Rig::new(|world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(FakeFish { rarity: "Rare", ..fish(2, "Tuna_2", -3.0, 0.0, 0.0) });
            world.hit_radius = 30.0;
        });
        let settings = Settings { harpoon_skip_rarities: vec!["common".into()], ..Settings::default() };
        rig.hunter = Hunter::new(HarpoonSettings::from(&settings));
        rig.hunter.start();
        rig.run_ms(1500);
        let shots: Vec<String> = rig.events.iter().filter_map(|event| if let Event::Shot { fish } = event { Some(fish.clone()) } else { None }).collect();
        assert_eq!(shots.first().map(String::as_str), Some("Tuna_2"));
        assert!(shots.iter().all(|fish| fish != "Cod_1"), "{shots:?}");
    }

    #[test]
    fn rarities_are_matched_by_name_and_an_unknown_one_is_shot() {
        let settings = Settings { harpoon_skip_rarities: vec!["Trash".into(), "Divine Secret".into()], ..Settings::default() };
        let harpoon = HarpoonSettings::from(&settings);
        assert!(harpoon.skips("trash") && harpoon.skips(" Divine Secret"));
        assert!(!harpoon.skips("Common") && !harpoon.skips("Brand New Rarity"));
    }

    #[test]
    fn an_unequipped_harpoon_is_equipped_by_its_slot_key() {
        let mut rig = Rig::new(|world| world.gun = Gun::InSlot(2));
        rig.run_ms(1000);
        assert_eq!(rig.sent(), [Sent::Tap(Key::Digit2)]);
        assert_eq!(rig.world.borrow().gun, Gun::Equipped);
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Seeking);
        assert!(rig.hunter.is_running());
    }

    #[test]
    fn only_the_harpoon_gun_in_hand_shoots() {
        let mut rig = hunting();
        // The hunt is under way (the gun was in hand at the start), then the hand cannot be read.
        rig.run_ms(20);
        rig.world.borrow_mut().gun = Gun::Unknown;
        rig.run_ms(2000);
        assert!(rig.shots().is_empty(), "a hand that cannot be read never shoots");
        assert!(rig.hunter.is_running());
        assert_eq!(rig.count(Sent::Down), 0);
        rig.world.borrow_mut().gun = Gun::Equipped;
        rig.run_ms(2000);
        assert_eq!(rig.shots(), ["Cod_1"]);
    }

    #[test]
    fn no_harpoon_stops_the_hunt_after_three_tries() {
        let mut rig = Rig::new(|world| world.gun = Gun::Missing);
        rig.run_ms(5000);
        assert_eq!(rig.events, [Event::Stopped("no harpoon gun found".to_string())]);
        assert!(!rig.hunter.is_running());
        assert!(rig.sent().is_empty());
        let mut stubborn = Rig::new(|world| {
            world.gun = Gun::InSlot(3);
            world.key_equips = false;
        });
        stubborn.run_ms(5000);
        assert_eq!(stubborn.count(Sent::Tap(Key::Digit3)), 3);
        assert_eq!(stubborn.events, [Event::Stopped("no harpoon gun found".to_string())]);
    }

    #[test]
    fn no_fish_waits_and_clicks_nothing() {
        let mut rig = Rig::new(|_| {});
        rig.run_ms(3000);
        assert!(rig.sent().is_empty());
        assert!(rig.events.is_empty());
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Seeking);
    }

    #[test]
    fn the_click_lands_ahead_of_a_moving_fish() {
        let mut rig = Rig::new(|world| world.fish.push(fish(1, "Cod_1", 0.0, 0.0, 2.0)));
        rig.run_ms(1000);
        let world = rig.world.borrow();
        let (fish_x, fish_y) = world.fish_at_move.expect("the cursor was aimed");
        let clicked = world.harpoon_clicks[0];
        let expected_x = fish_x + 50.0 * 2.0 * 0.25;
        assert!((clicked.0 as f32 - expected_x).abs() <= 2.0, "clicked {clicked:?}, wanted x {expected_x}");
        assert!(clicked.0 as f32 > fish_x + 20.0, "well ahead of the fish");
        assert!((clicked.1 as f32 - fish_y).abs() <= 1.0);
    }

    #[test]
    fn a_shot_without_a_minigame_is_a_miss_and_a_fish_missed_three_times_is_left_alone() {
        let mut rig = Rig::new(|world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 3.0, 0.0, 0.0));
        });
        rig.run_ms(15_000);
        assert_eq!(rig.shots()[..4], ["Cod_1", "Cod_1", "Cod_1", "Eel_2"]);
        assert!(rig.events.contains(&Event::Missed));
        assert!(rig.hunter.status().missed >= 3);
    }

    #[test]
    fn every_pull_button_is_clicked_once() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_gain = 0.0;
        rig.run_ms(1500);
        assert!(rig.world.borrow().minigame, "the shot hit");
        rig.run_ms(2000);
        let world = rig.world.borrow();
        assert!(world.appearances >= 5);
        assert_eq!(world.pull_clicks, world.appearances, "one click per appearance");
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Pulling);
    }

    #[test]
    fn a_pull_button_that_stopped_growing_is_clicked_on_a_small_screen() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_gain = 0.0;
        rig.world.borrow_mut().pull_size = 50.0;
        rig.run_ms(3500);
        let world = rig.world.borrow();
        assert!(world.minigame);
        assert!(world.appearances >= 2);
        assert!(world.pull_clicks >= world.appearances, "{} clicks, {} appearances", world.pull_clicks, world.appearances);
    }

    #[test]
    fn a_growing_pull_button_is_clicked_only_once_it_has_stopped_growing() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_gain = 0.0;
        rig.world.borrow_mut().pull_size = 100.0;
        rig.world.borrow_mut().pull_grow_ms = 48;
        rig.run_ms(3500);
        let world = rig.world.borrow();
        assert!(world.pull_clicks > 0, "the grown button is clicked");
        assert_eq!(world.smallest_clicked, Some(100.0), "never while it grows");
    }

    #[test]
    fn the_cursor_slides_onto_each_pull_button_before_its_click() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_gain = 0.0;
        rig.run_ms(1500);
        let start = rig.sent().len();
        rig.run_ms(1000);
        let sent = rig.sent()[start..].to_vec();
        let first_click = sent.iter().position(|s| *s == Sent::Down).expect("a PULL click");
        let mut moves: Vec<(i32, i32)> = sent[..first_click].iter().filter_map(|s| if let Sent::Move(x, y) = s { Some((*x, *y)) } else { None }).collect();
        moves.dedup();
        assert!(moves.len() >= 2, "the cursor goes most of the way, then onto the button: {moves:?}");
    }

    #[test]
    fn a_pull_button_still_popping_in_is_not_clicked() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        rig.run_ms(3000);
        let world = rig.world.borrow();
        assert!(world.minigame);
        assert_eq!(world.pull_clicks, 0);
        assert_eq!(rig.sent().iter().filter(|sent| **sent == Sent::Down).count(), 1, "only the harpoon click");
    }

    #[test]
    fn a_full_bar_is_a_catch() {
        let mut rig = hunting();
        rig.run_ms(2500);
        let caught: Vec<&Event> = rig.events.iter().filter(|event| matches!(event, Event::Caught { .. })).collect();
        assert_eq!(caught.len(), 1, "{:?}", rig.events);
        match caught[0] {
            Event::Caught { fish, duration } => {
                assert_eq!(fish, "Cod_1");
                assert!(*duration > Duration::from_millis(300) && *duration < Duration::from_secs(6), "{duration:?}");
            }
            _ => unreachable!(),
        }
        assert_eq!(rig.hunter.status().caught, 1);
        assert!(rig.world.borrow().pull_clicks >= 4);
        assert!(!rig.shots().is_empty());
    }

    #[test]
    fn a_minigame_over_the_cap_is_lost() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        rig.run_ms(179_000);
        assert!(rig.events.iter().all(|event| !matches!(event, Event::Lost { .. } | Event::Caught { .. })));
        rig.run_ms(3000);
        assert_eq!(rig.events.iter().filter(|event| **event == Event::Lost { fish: "Cod_1".to_string() }).count(), 1);
        assert_eq!(rig.hunter.status().lost, 1);
        assert!(rig.events.iter().all(|event| !matches!(event, Event::Caught { .. })));
    }

    #[test]
    fn a_minigame_that_closes_with_a_nearly_full_bar_is_a_catch_and_with_an_empty_bar_a_loss() {
        let mut won = hunting();
        won.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        won.run_ms(1500);
        won.world.borrow_mut().progress = 0.92;
        won.run_ms(20);
        won.world.borrow_mut().minigame = false;
        won.run_ms(100);
        assert!(won.events.iter().any(|event| matches!(event, Event::Caught { .. })), "{:?}", won.events);
        let mut lost = hunting();
        lost.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        lost.run_ms(1500);
        lost.world.borrow_mut().minigame = false;
        lost.run_ms(100);
        assert!(lost.events.iter().any(|event| matches!(event, Event::Lost { .. })), "{:?}", lost.events);
    }

    #[test]
    fn the_dot_is_red_white_or_unknown() {
        assert_eq!(Dot::of(RED), Dot::Red);
        assert_eq!(Dot::of(WHITE), Dot::White);
        assert_eq!(Dot::of([0.5, 0.5, 0.5]), Dot::Unknown);
        assert_eq!(Dot::of([1.0, 0.6, 0.2]), Dot::Unknown);
    }

    #[test]
    fn a_red_dot_shoots() {
        let mut rig = hunting();
        rig.world.borrow_mut().dot = DotMode::Fixed(RED);
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Cod_1"]);
        assert!(rig.world.borrow().minigame, "the shot hit");
    }

    #[test]
    fn a_white_dot_does_not_shoot_and_that_fish_is_left_for_another() {
        let mut rig = Rig::new(|world| {
            // Cod_1 is nearer the centre and is aimed at first, but it is out of range.
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.hit_radius = 30.0;
            world.dot = DotMode::OutOfRange(vec![1]);
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
        let world = rig.world.borrow();
        assert!(world.sent.contains(&Sent::Move(550, 500)), "Cod_1 was aimed at: {:?}", world.sent);
        assert_eq!(world.harpoon_clicks, [(701, 500)], "no click on Cod_1");
    }

    #[test]
    fn a_dot_always_white_never_shoots() {
        let mut rig = hunting();
        rig.world.borrow_mut().dot = DotMode::Fixed(WHITE);
        rig.run_ms(5000);
        assert!(rig.shots().is_empty());
        assert_eq!(rig.count(Sent::Down), 0);
        assert!(rig.hunter.is_running(), "it keeps looking");
    }

    #[test]
    fn a_dot_of_another_colour_shoots_as_before() {
        let mut rig = hunting();
        rig.world.borrow_mut().dot = DotMode::Fixed([0.2, 0.7, 0.3]);
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Cod_1"]);
    }

    #[test]
    fn the_fish_nearest_the_player_is_preferred() {
        let mut rig = Rig::new(|world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.player = Some([4.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    /// A rig whose hunter goes for the rarest fish.
    fn rarest(setup: impl FnOnce(&mut World)) -> Rig {
        let mut rig = Rig::new(setup);
        let settings = Settings { harpoon_target: HarpoonTarget::Rarest, ..Settings::default() };
        rig.hunter = Hunter::new(HarpoonSettings::from(&settings));
        rig.hunter.start();
        rig
    }

    #[test]
    fn the_rarest_target_shoots_the_rarer_fish_even_when_it_is_farther() {
        let mut rig = rarest(|world| {
            world.fish.push(fish(1, "Cod_1", 4.0, 0.0, 0.0));
            world.fish.push(FakeFish { rarity: "Legendary", ..fish(2, "Eel_2", 1.0, 0.0, 0.0) });
            world.player = Some([4.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    #[test]
    fn equally_rare_fish_go_to_the_nearest_under_the_rarest_target() {
        let mut rig = rarest(|world| {
            world.fish.push(FakeFish { rarity: "Mythical", ..fish(1, "Cod_1", 1.0, 0.0, 0.0) });
            world.fish.push(FakeFish { rarity: "Mythical", ..fish(2, "Eel_2", 4.0, 0.0, 0.0) });
            world.fish.push(fish(3, "Carp_3", 3.9, 0.0, 0.0));
            world.player = Some([4.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    #[test]
    fn an_unknown_rarity_ranks_with_the_specials() {
        assert!(rarity_rank("Brand New Tier") > rarity_rank("Secret") && rarity_rank("Brand New Tier") < rarity_rank("Divine Secret"));
        assert!(rarity_rank("relic") > rarity_rank("Secret") && rarity_rank("Common") > rarity_rank("Trash"));
        assert!(rarity_rank("Divine Secret") > rarity_rank("Seed"), "Divine Secret comes above everything");
        assert_eq!(rarity_rank("Seed"), rarity_rank("Limited+"), "special rarities tie, the nearest goes first");
        assert!(rarity_rank("Divine Secret") > rarity_rank("Secret") && rarity_rank("Secret") > rarity_rank("Exotic"));
        let mut rig = rarest(|world| {
            world.fish.push(FakeFish { rarity: "Secret", ..fish(1, "Cod_1", 1.0, 0.0, 0.0) });
            world.fish.push(FakeFish { rarity: "Brand New Tier", ..fish(2, "Eel_2", 4.0, 0.0, 0.0) });
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
        assert!(rig.hunter.unknown_rarities.contains("brand new tier"));
    }

    #[test]
    fn a_rarest_fish_out_of_range_is_left_for_the_next_rarest() {
        let mut rig = rarest(|world| {
            world.fish.push(FakeFish { rarity: "Exotic", ..fish(1, "Cod_1", 1.0, 0.0, 0.0) });
            world.fish.push(FakeFish { rarity: "Rare", ..fish(2, "Eel_2", 4.0, 0.0, 0.0) });
            world.fish.push(fish(3, "Carp_3", -2.0, 0.0, 0.0));
            world.hit_radius = 30.0;
            world.dot = DotMode::OutOfRange(vec![1]);
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    /// A rig whose hunter shoots the fish on `first` before any other, with the target `target`.
    fn shoot_first(first: &[&str], target: HarpoonTarget, setup: impl FnOnce(&mut World)) -> Rig {
        let mut rig = Rig::new(setup);
        let settings = Settings { harpoon_target: target, harpoon_priority_fish: first.iter().map(|name| name.to_string()).collect(), ..Settings::default() };
        rig.hunter = Hunter::new(HarpoonSettings::from(&settings));
        rig.hunter.start();
        rig
    }

    #[test]
    fn a_listed_fish_beats_a_nearer_and_a_rarer_unlisted_one() {
        for target in [HarpoonTarget::Nearest, HarpoonTarget::Rarest] {
            let mut rig = shoot_first(&["scallopedhammerhead"], target, |world| {
                world.fish.push(FakeFish { rarity: "Divine Secret", ..fish(1, "Cod_1", 4.0, 0.0, 0.0) });
                world.fish.push(fish(2, "Shiny Albino Scalloped_Hammerhead_2", 1.0, 0.0, 0.0));
                world.player = Some([4.0, 0.0, DEPTH]);
                world.hit_radius = 30.0;
            });
            rig.run_ms(1500);
            assert_eq!(rig.shots(), ["Shiny Albino Scalloped_Hammerhead_2"], "{target:?}");
        }
    }

    #[test]
    fn without_a_listed_fish_in_view_the_target_rule_picks() {
        let mut rig = shoot_first(&["Scalloped Hammerhead"], HarpoonTarget::Nearest, |world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.player = Some([4.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    #[test]
    fn a_listed_fish_out_of_range_is_left_for_the_others() {
        let mut rig = shoot_first(&["Cod"], HarpoonTarget::Nearest, |world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.player = Some([1.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
            world.dot = DotMode::OutOfRange(vec![1]);
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Eel_2"]);
    }

    /// The distinct cursor moves from the minigame's first PULL button showing up to its first click, with a
    /// hunter whose glide takes `travel_ms`.
    fn moves_onto_the_first_pull(travel_ms: u64) -> Vec<(i32, i32)> {
        let mut rig = hunting();
        let settings = Settings { harpoon_travel_ms: travel_ms, ..Settings::default() };
        rig.hunter = Hunter::new(HarpoonSettings::from(&settings));
        rig.hunter.start();
        rig.world.borrow_mut().pull_gain = 0.0;
        rig.run_ms(1500);
        assert!(rig.world.borrow().minigame, "the shot hit");
        let start = rig.sent().len();
        rig.run_ms(1000);
        let sent = rig.sent()[start..].to_vec();
        let first_click = sent.iter().position(|s| *s == Sent::Down).expect("a PULL click");
        let mut moves: Vec<(i32, i32)> = sent[..first_click].iter().filter_map(|s| if let Sent::Move(x, y) = s { Some((*x, *y)) } else { None }).collect();
        moves.dedup();
        moves
    }

    #[test]
    fn the_glide_onto_a_pull_button_takes_the_travel_time() {
        let instant = moves_onto_the_first_pull(0);
        let today = moves_onto_the_first_pull(10);
        let slow = moves_onto_the_first_pull(100);
        assert_eq!(instant.len(), 1, "zero jumps straight onto the button: {instant:?}");
        assert_eq!(today.len(), 2, "10 ms: most of the way, then onto the button, as before: {today:?}");
        assert!(slow.len() >= 10, "a longer travel takes more steps: {slow:?}");
        assert_eq!((instant.last(), today.last()), (slow.last(), slow.last()), "every glide ends on the button");
    }

    #[test]
    fn without_the_player_the_fish_nearest_the_centre_is_picked() {
        let mut rig = Rig::new(|world| {
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.player = None;
            world.hit_radius = 30.0;
        });
        rig.run_ms(1500);
        assert_eq!(rig.shots(), ["Cod_1"]);
    }

    #[test]
    fn the_range_seen_is_kept_and_logged_once_at_the_end() {
        let mut rig = Rig::new(|world| {
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.fish.push(fish(2, "Eel_2", 4.0, 0.0, 0.0));
            world.player = Some([0.0, 0.0, DEPTH]);
            world.hit_radius = 30.0;
            world.dot = DotMode::OutOfRange(vec![2]);
        });
        // Cod_1, the nearer, is in range and is shot: its distance is the farthest red dot so far.
        rig.run_ms(1500);
        assert_eq!(rig.hunter.range.red_max, Some(1.0));
        let mut ports = Ports { game: &mut rig.game, window: &rig.window, input: &mut rig.pad };
        rig.hunter.stop(&mut ports).unwrap();
        assert_eq!(rig.hunter.range.red_max, None, "taken by the log at the end of the hunt");
    }

    #[test]
    fn nothing_is_clicked_while_roblox_is_not_in_front() {
        let mut rig = Rig::new(|world| {
            world.foreground = false;
            world.fish.push(fish(1, "Cod_1", 1.0, 0.0, 0.0));
            world.hit_radius = 30.0;
        });
        rig.run_ms(2000);
        assert!(rig.sent().is_empty());
        assert_eq!(rig.events, [Event::Paused]);
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Paused);
        rig.world.borrow_mut().foreground = true;
        rig.run_ms(1000);
        assert_eq!(rig.events[..2], [Event::Paused, Event::Resumed]);
        assert!(rig.count(Sent::Down) >= 1);
    }

    #[test]
    fn stop_releases_the_button() {
        let mut rig = hunting();
        for _ in 0..300 {
            rig.tick();
            if rig.world.borrow().down {
                break;
            }
        }
        assert!(rig.world.borrow().down, "the harpoon click went down");
        let mut ports = Ports { game: &mut rig.game, window: &rig.window, input: &mut rig.pad };
        rig.hunter.stop(&mut ports).unwrap();
        assert!(!rig.hunter.is_running());
        assert!(!rig.world.borrow().down);
        assert_eq!(rig.sent().last(), Some(&Sent::Up));
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Off);
    }

    #[test]
    fn a_refused_input_stops_the_hunt() {
        let mut rig = hunting();
        rig.world.borrow_mut().refuses = true;
        rig.run_ms(1000);
        assert!(matches!(rig.events.last(), Some(Event::Stopped(_))));
        assert!(!rig.hunter.is_running());
    }

    fn takeover(gun: Gun) -> Rig {
        let mut rig = Rig::new(|world| {
            world.gun = gun;
            world.minigame = true;
            world.opened_ms = 0;
            world.pull_gain = 0.25;
        });
        rig.run_ms(4000);
        rig
    }

    #[test]
    fn a_fight_on_screen_at_start_is_taken_over_without_a_slot_key() {
        for gun in [Gun::Equipped, Gun::InSlot(2), Gun::Unknown, Gun::Missing] {
            let rig = takeover(gun);
            assert!(rig.sent().iter().all(|sent| !matches!(sent, Sent::Tap(_))), "{gun:?}: {:?}", rig.sent());
            assert!(rig.world.borrow().pull_clicks > 0, "{gun:?}: the fight is played");
            assert!(
                rig.events.iter().any(|event| matches!(event, Event::Caught { fish, .. } if fish == TAKEN_OVER)),
                "{gun:?}: {:?}",
                rig.events
            );
        }
    }

    #[test]
    fn pull_only_never_aims_or_shoots_and_plays_a_minigame_the_player_opened() {
        let mut rig = hunting();
        rig.hunter.start_pull_only();
        rig.run_ms(3000);
        assert!(rig.sent().is_empty(), "nothing is sent while no minigame shows: {:?}", rig.sent());
        assert!(rig.shots().is_empty());
        {
            let mut world = rig.world.borrow_mut();
            world.minigame = true;
            world.opened_ms = world.now_ms;
            world.pull_gain = 0.25;
        }
        rig.run_ms(4000);
        assert!(rig.sent().iter().all(|sent| !matches!(sent, Sent::Tap(_))), "no slot key: {:?}", rig.sent());
        assert!(rig.world.borrow().pull_clicks > 0, "the fight is played");
        assert!(rig.events.iter().any(|event| matches!(event, Event::Caught { .. })), "{:?}", rig.events);
        assert!(rig.shots().is_empty(), "the player's fish is never shot at");
        assert!(rig.hunter.is_running());
    }

    #[test]
    fn a_70_s_fight_is_played_to_the_end_and_caught() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_gain = 0.4 / 70.0;
        rig.run_ms(80_000);
        let first = rig.events.iter().find(|event| matches!(event, Event::Caught { .. } | Event::Lost { .. }));
        assert!(matches!(first, Some(Event::Caught { .. })), "{:?}", rig.events);
        assert!(rig.world.borrow().pull_clicks >= 170);
        assert!(rig.hunter.is_running());
    }

    fn results(rig: &Rig) -> Vec<Event> {
        rig.events.iter().filter(|event| matches!(event, Event::Caught { .. } | Event::Lost { .. })).cloned().collect()
    }

    #[test]
    fn a_minigame_with_no_pull_button_is_lost_once_when_it_closes() {
        let mut rig = hunting();
        rig.world.borrow_mut().hide_pull = true;
        rig.run_ms(MINIGAME_STUCK.as_millis() as u64 + 2000);
        assert!(results(&rig).is_empty(), "{:?}", rig.events);
        assert_eq!(rig.hunter.status().phase, HarpoonPhase::Resting);
        {
            let mut world = rig.world.borrow_mut();
            world.minigame = false;
            world.fish.clear();
        }
        rig.run_ms(10_000);
        assert_eq!(results(&rig), vec![Event::Lost { fish: "Cod_1".to_string() }]);
        assert_eq!(rig.hunter.status().lost, 1);
        assert!(rig.hunter.is_running());
    }

    #[test]
    fn a_minigame_with_no_pull_button_that_never_closes_halts_with_one_loss() {
        let mut rig = hunting();
        rig.world.borrow_mut().hide_pull = true;
        rig.run_ms(120_000);
        assert!(!rig.hunter.is_running());
        assert_eq!(results(&rig), vec![Event::Lost { fish: "Cod_1".to_string() }]);
        assert_eq!(rig.events.iter().filter(|event| matches!(event, Event::Stopped(_))).count(), 1);
    }

    #[test]
    fn an_unclickable_pull_that_stays_forever_halts_the_hunt() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        rig.run_ms(600_000);
        assert!(!rig.hunter.is_running(), "{:?}", rig.events);
        assert_eq!(rig.events.iter().filter(|event| **event == Event::Stopped("the minigame will not close".to_string())).count(), 1);
        assert_eq!(results(&rig), vec![Event::Lost { fish: "Cod_1".to_string() }]);
        assert_eq!(rig.hunter.status().lost, 1);
        assert_eq!(rig.world.borrow().pull_clicks, 0);
    }

    #[test]
    fn a_fight_stuck_8_s_then_pulled_again_is_counted_once_as_caught() {
        let mut rig = hunting();
        rig.world.borrow_mut().hide_pull = true;
        rig.run_ms(MINIGAME_STUCK.as_millis() as u64 + 2000);
        assert!(results(&rig).is_empty(), "{:?}", rig.events);
        {
            let mut world = rig.world.borrow_mut();
            world.hide_pull = false;
            world.fish.clear();
        }
        rig.run_ms(20_000);
        let results = results(&rig);
        assert_eq!(results.len(), 1, "{:?}", rig.events);
        assert!(matches!(&results[0], Event::Caught { fish, .. } if fish == "Cod_1"), "{results:?}");
        let status = rig.hunter.status();
        assert_eq!((status.caught, status.lost, status.shots), (1, 0, 1));
        assert!(!rig.world.borrow().minigame);
        assert!(rig.hunter.is_running());
    }

    #[test]
    fn a_fight_over_the_cap_that_then_closes_is_one_loss() {
        let mut rig = hunting();
        rig.world.borrow_mut().pull_size = PULL_MIN_PX - 1.0;
        rig.run_ms(MINIGAME_CAP.as_millis() as u64 + 3000);
        assert_eq!(results(&rig), vec![Event::Lost { fish: "Cod_1".to_string() }]);
        {
            let mut world = rig.world.borrow_mut();
            world.minigame = false;
            world.fish.clear();
        }
        rig.run_ms(20_000);
        assert_eq!(results(&rig), vec![Event::Lost { fish: "Cod_1".to_string() }]);
        assert_eq!(rig.hunter.status().lost, 1);
        assert!(rig.hunter.is_running());
    }
}
