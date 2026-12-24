// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! The one thread that owns the Roblox attach, runs the macro and the aquarium task, writes catches,
//! and publishes a snapshot for the GUI.

use std::ops::ControlFlow;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
#[cfg(any(test, feature = "dev-tools"))]
use crate::aquarium::DryWheel;
#[cfg(feature = "dev-tools")]
use crate::discord::DryOutbox;
#[cfg(any(test, feature = "dev-tools"))]
use crate::offsets::offsets_line;

use serde_json::Value;

use crate::applog;
use crate::recharge;
use crate::rodswap;
use crate::reeltrace;
use crate::aquarium::dump::DumpFile;
use crate::aquarium::schedule::{INTERVAL, MAX_SKIPS, RETRY_GAP, Schedule};
use crate::aquarium::{self, AquariumGame, Gate, Ports, Progress, SendWheel, Task, WheelSink};
use crate::catchinfo::{Announcement, FishWatch};
use crate::catchlog::{self, CatchRecord, FishInfo, RecentCatches};
use crate::coords::{ClientRect, ScreenPoint};
use crate::discord::{self, Outbox, Pinger, Summary};
use crate::error::{ReadFault, StopReason};
use crate::chores::{Arbiter, Chore};
use crate::appraise;
use crate::enchant;
use crate::totem::{self, Keeper};
use crate::explorer;
use crate::nuke::{self, NukeGame};
use crate::fishing::{FishingGame, Io, Macro, MacroEvent, Phase, PowerRead, ReelState, ShakeButton, ShakeTiming, Status};
use crate::game::{Enchant, MemoryGame, ReelExtras};
use crate::input::{InputError, InputSink, Key, SendInputSink};
use crate::instance::{Game, UNREADABLE_NAME};
use crate::offsets::{self, Choice, Fetch, Offsets, OffsetsStatus, Origin, SourceOptions, Sources};
use crate::process::{self, Process};
use crate::reel::{AdaptiveController, BeamSnapshot, ReelSettings};
use crate::robloxlog::{LogEvent, LogFollower};
use crate::rod::{self, ROD_READ_DELAY, ROD_WATCH_INTERVAL, RodTracker};
use crate::session::{FISCH_UNIVERSE_ID, Session};
use crate::settings::{self, ConfigName, Mode, Settings};
use crate::harpoon::{self, HarpoonPhase, HarpoonSettings, HarpoonStatus};
use crate::stats::SessionStats;
use crate::pace::{self, PreciseClock, TickProfile, TickSample};
use crate::win32::{self, FineTimer, ThreadBoost};
use crate::window::{GameWindow, RobloxWindow};
use crate::world::{self, WorldEvent, WorldState, WorldWatch};

/// The fast loop, while the macro or an aquarium run is active: 120 ticks per second.
pub(crate) const TICK: Duration = Duration::from_nanos(8_333_333);
/// The fast loop while a reel is on. Kept at 120 Hz: the game draws a frame about every 7.5 ms, so a faster loop
/// would cut at most a frame of delay, and only once the debug log's tick breakdown shows the reads leave room.
const REEL_TICK: Duration = TICK;
/// How long the same appraise ending is logged only once.
const APPRAISE_LOG_QUIET: Duration = Duration::from_secs(30);
/// The loop period while nothing is running but Roblox is attached and the Nuke balancer is on: the minigame
/// starts fast and is looked for this often, even with the macro stopped.
const NUKE_WATCH: Duration = Duration::from_millis(10);
/// The loop period while nothing is running.
const IDLE: Duration = Duration::from_millis(100);
/// Attach checks, Roblox log polling, rod and extras reads.
const SLOW_CLOCK: Duration = Duration::from_secs(1);
/// The once-a-second reads (log, link, rod and gear) take long enough to freeze the reel for a few hundred
/// milliseconds, which lets the bar drift off the fish. They wait while a reel is on, but never longer than this,
/// so a closed Roblox is still noticed.
const SLOW_CLOCK_REEL_DEFER: Duration = Duration::from_secs(15);
/// How often the rod's enchants and stats are read.
const GEAR_READ_GAP: Duration = Duration::from_secs(2);
/// The GUI is asked to repaint at most 30 times a second.
const REPAINT_GAP: Duration = Duration::from_millis(33);
/// Automatic requests to the offsets sources are at least this far apart.
const AUTO_RETRY_GAP: Duration = Duration::from_secs(60);
/// Two looks for the offsets in the game are at least this far apart.
const FINDER_GAP: Duration = Duration::from_secs(10);
/// Presses of the Retry button are at least this far apart.
const MANUAL_RETRY_GAP: Duration = Duration::from_secs(10);
/// The wait after the 1st, 2nd and 3rd failed probe. A probe often fails only because Roblox is still loading.
const PROBE_WAITS: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10)];
/// The wait after every later failed probe.
const PROBE_WAIT_LATER: Duration = Duration::from_secs(30);
/// Failed probes while a game is joined before the offsets are blamed.
const PROBE_GIVE_UP: u32 = 4;
/// One bad GUI read while the game rebuilds its GUI is normal. This many in a row is not.
const GUI_CHECK_TRIES: u32 = 3;
/// After a feeding run that may have left its window open, a late opening is watched for this long.
const AQUARIUM_WATCH: Duration = Duration::from_secs(10);
/// What a feeding run takes on top of its own time cap: closing the window.
const AQUARIUM_OVERHEAD: Duration = Duration::from_secs(8);
/// How often the measured tick interval is logged.
const TICK_REPORT: Duration = Duration::from_secs(60);
/// A catch row waits this long for its fish info, then is written without it.
const CATCH_GIVE_UP: Duration = Duration::from_secs(2);
/// How often announcements and special traits are read.
const FISH_READ_GAP: Duration = Duration::from_millis(100);
/// The world state is read at most this often, on a thread of its own.
const WORLD_READ_GAP: Duration = Duration::from_secs(5);
/// The custom offsets address is used once it has been left alone this long, so a half-typed one is never asked.
const URL_SETTLE: Duration = Duration::from_millis(1500);
#[cfg(feature = "dev-tools")]
/// How often a timed run looks at the snapshot.
const RUN_SAMPLE: Duration = Duration::from_millis(100);
const WATCHED_PATHS: [&str; 2] = ["LocalPlayer.PlayerGui.reel", "Character"];
/// The note after a panic, for when the macro was off and has no stop reason to show.
const PANIC_NOTE: &str = "Internal error: the macro was stopped, see the log";
/// The notes of the "Send test" button.
const DISCORD_TEST_NOTE: &str = "Discord test queued: the Log tab says if it was sent";
const NO_WEBHOOK_NOTE: &str = "Discord: paste a webhook address in Settings first";
/// When a recharge run may go again after it failed, or after no plain Enchant Relic showed.
const RECHARGE_RETRY: Duration = Duration::from_secs(5 * 60);
const RECHARGE_EMPTY_RETRY: Duration = Duration::from_secs(10 * 60);
/// When a rod swap may go again after it failed.
const ROD_SWAP_RETRY: Duration = Duration::from_secs(5 * 60);
/// Failed swaps in a row to one rod before its rules are left alone until the next Start.
const ROD_SWAP_MAX_FAILURES: u32 = 3;
/// How often the rod swapper reads the Equipment Bag's cards, between catches only.
const ROD_CARDS_READ_GAP: Duration = Duration::from_secs(30);
/// A run that catches nothing for this long is told on Discord, once until the next catch.
const STALLED_AFTER: Duration = Duration::from_secs(5 * 60);
/// After a stop on a fault the run starts again by itself after these waits, one per stop in a row; the last one is
/// used from then on. The first is short, so a reel still up is picked up again.
const RESUME_WAITS: [Duration; 5] =
    [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(300)];
/// A run that lasts this long after such a start counts as well again: its next stop waits the first wait.
const RESUME_WELL: Duration = Duration::from_secs(10 * 60);
/// A start that has not been possible for this long after the stop is given up.
const RESUME_WINDOW: Duration = Duration::from_secs(15 * 60);
/// No swap is decided until the world has been read for this long, so a fresh server's first reads settle.
const ROD_SWAP_WORLD_SETTLE: Duration = Duration::from_secs(10);
/// A swapped rod is kept at least this long, unless a rule higher in the list wants another or its own rule gives
/// it a shorter turn.
const ROD_SWAP_MIN_DWELL: Duration = Duration::from_secs(3 * 60);
/// A Start pressed in this app while Roblox was not the window right behind it: the run waits for Roblox.
const CLICK_INTO_ROBLOX_NOTE: &str = "Click into Roblox to start";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachStatus {
    WaitingForRoblox,
    WaitingForOffsets,
    CheckingOffsets,
    OffsetsDontFit,
    JoinFisch,
    Attached,
}

/// What the GUI shows. Rebuilt on every step and copied by the GUI under a short lock.
#[derive(Clone)]
pub struct Snapshot {
    pub attach: AttachStatus,
    pub offsets: OffsetsStatus,
    pub status: Status,
    pub rod: Option<String>,
    /// The fish counted on the Main tab. Empty: none.
    pub target_fish: String,
    /// A rod profile from the settings applies to the rod in hand.
    pub rod_profile: bool,
    pub enchants: Vec<Enchant>,
    /// The rod's live stats, (name, value) in the game's order.
    pub rod_stats: Vec<(String, String)>,
    pub runtime: Duration,
    pub stats: SessionStats,
    /// The Noiseform state of the last reel the macro read.
    pub beams: Option<BeamSnapshot>,
    /// The world state in one line, once it has been read: "Rain · Night · Autumn · Whales".
    #[allow(dead_code)] // the World tab no longer draws the one-line summary; worker tests still read it
    pub world: Option<Arc<str>>,
    /// The same world state field by field, for the hunts line on the Fish tab.
    pub world_state: Option<Arc<WorldState>>,
    pub note: Option<String>,
    /// What the harpoon hunt is doing. Some while a hunt runs, and while the mode is Harpoon and no rod run is on.
    pub harpoon: Option<HarpoonStatus>,
    /// The job between catches that runs now, such as "Feeding the aquarium".
    pub chore: Option<String>,
    /// Auto enchant is rolling.
    pub enchanting: bool,
    /// Auto appraise is paying the Appraiser.
    pub appraising: bool,
    /// How auto appraise is going or how its last run ended: tries, C$ spent and the last result.
    pub appraise_status: Option<String>,
    /// The rods the Equipment Bag listed at the last read, for the rod swapper's picker. Empty until read, and
    /// empty while the rod swapper is off.
    pub owned_rods: Vec<String>,
    /// Proactive mode is watching for casts made by hand: what it is doing, for the status line.
    pub proactive: Option<String>,
}

impl Snapshot {
    /// The macro or a harpoon hunt is on.
    pub fn is_running(&self) -> bool {
        self.status.phase != Phase::Off
            || self.harpoon.as_ref().is_some_and(|harpoon| harpoon.phase != HarpoonPhase::Off)
            || self.enchanting
            || self.appraising
            || self.proactive.is_some()
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            attach: AttachStatus::WaitingForRoblox,
            offsets: OffsetsStatus::Unknown,
            status: Status { phase: Phase::Off, paused: false, power: None, progress: None, reel: None, stop_reason: None },
            rod: None,
            target_fish: String::new(),
            rod_profile: false,
            enchants: Vec::new(),
            rod_stats: Vec::new(),
            runtime: Duration::ZERO,
            stats: SessionStats::default(),
            beams: None,
            world: None,
            world_state: None,
            note: None,
            harpoon: None,
            chore: None,
            enchanting: false,
            appraising: false,
            appraise_status: None,
            owned_rods: Vec::new(),
            proactive: None,
        }
    }
}

#[derive(Debug)]
pub enum Command {
    Toggle,
    Start,
    Stop,
    SetSettings(Box<Settings>),
    RetryOffsets,
    ExportWatched,
    /// Sends a test message to the Discord webhook in the settings.
    TestDiscord,
    /// Starts auto enchant with the relic in hand, or stops it while it runs.
    Enchant,
    /// Owner build: runs one chore now, with the macro stopped, to test it.
    Test(TestRun),
    Shutdown,
}

/// A chore the owner runs by hand from the Rod tab, without fishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestRun {
    /// Equips this rod through the Equipment Bag.
    RodSwap(String),
    /// Uses one Enchant Relic on the rod in hand.
    Recharge,
    /// Uses the first totem of the totem rules.
    Totem,
}

pub struct WorkerHandle {
    pub commands: Sender<Command>,
    pub snapshot: Arc<Mutex<Snapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts the worker.
pub fn spawn(settings: Settings, repaint: Box<dyn Fn() + Send>) -> WorkerHandle {
    spawn_with(settings, repaint, Deps::live)
}

/// Starts the worker thread. The dependencies are made on that thread, because they need not be `Send`.
fn spawn_with(settings: Settings, repaint: Box<dyn Fn() + Send>, deps: fn() -> Deps) -> WorkerHandle {
    let (commands, inbox) = mpsc::channel();
    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let outlets = Outlets { shared: Arc::clone(&snapshot), repaint };
    let thread = thread::spawn(move || Worker::new(settings, deps(), outlets).run(&inbox));
    WorkerHandle { commands, snapshot, thread: Some(thread) }
}

/// Previous deadline plus the interval when that is still ahead, otherwise now.
/// A late tick is never followed by a burst of catch-up ticks.
pub fn next_deadline(previous: Instant, now: Instant, interval: Duration) -> Instant {
    let next = previous + interval;
    if next > now { next } else { now }
}

pub fn status_line(snapshot: &Snapshot) -> String {
    let text = match snapshot.attach {
        AttachStatus::WaitingForRoblox => "Waiting for Roblox",
        AttachStatus::WaitingForOffsets => "Waiting for offsets",
        AttachStatus::CheckingOffsets => "Checking offsets against Roblox",
        AttachStatus::OffsetsDontFit => "Offsets don't work with this Roblox build",
        AttachStatus::JoinFisch => "Join Fisch to start",
        AttachStatus::Attached => {
            if let Some(chore) = snapshot.chore.as_ref().filter(|_| snapshot.is_running()) {
                return chore.clone();
            }
            if let Some(line) = &snapshot.proactive {
                return line.clone();
            }
            return match &snapshot.harpoon {
                Some(harpoon) => harpoon_line(harpoon, &snapshot.status, Instant::now()),
                None => macro_line(&snapshot.status),
            };
        }
    };
    text.to_string()
}

/// The model name of a roaming fish without its hex id: `Cod_59b60` is `Cod`.
pub fn harpoon_fish_name(model: &str) -> &str {
    match model.rsplit_once('_') {
        Some((name, id)) if !name.is_empty() && !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit()) => name,
        _ => model,
    }
}

/// " · 62%" for a part filled, or nothing.
fn percent(part: Option<f32>) -> String {
    part.map(|part| format!(" \u{b7} {:.0}%", part.clamp(0.0, 1.0) * 100.0)).unwrap_or_default()
}

fn harpoon_line(harpoon: &HarpoonStatus, status: &Status, now: Instant) -> String {
    let fish = harpoon.target.as_deref().map_or("fish", harpoon_fish_name);
    match harpoon.phase {
        HarpoonPhase::Off => status.stop_reason.clone().unwrap_or_else(|| "Ready".to_string()),
        HarpoonPhase::Paused => "Paused: Roblox is not the active window".to_string(),
        HarpoonPhase::Equipping => "Equipping the harpoon gun".to_string(),
        HarpoonPhase::Seeking if harpoon.no_fish => "No fish in view".to_string(),
        HarpoonPhase::Seeking => "Looking for fish".to_string(),
        HarpoonPhase::Aiming => format!("Aiming at {fish}"),
        HarpoonPhase::Shooting => format!("Shot at {fish}"),
        HarpoonPhase::Pulling => format!("Pulling {fish}{}", percent(harpoon.progress)),
        HarpoonPhase::Resting => {
            let done = match harpoon.last_result {
                Some(true) => format!("Caught {fish}"),
                Some(false) => format!("Lost {fish}"),
                None => "Reloading".to_string(),
            };
            match harpoon.cooldown_until.map(|until| until.saturating_duration_since(now)).filter(|left| !left.is_zero()) {
                Some(left) => format!("{done} \u{b7} reloading {:.1} s", left.as_secs_f32()),
                None => done,
            }
        }
    }
}

/// The reason text of a hunt that ended by itself, starting with a capital.
fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn macro_line(status: &Status) -> String {
    let text = match status.phase {
        Phase::Off => return status.stop_reason.clone().unwrap_or_else(|| "Ready".to_string()),
        _ if status.paused => "Paused: Roblox is not the active window",
        Phase::Casting => return format!("Casting{}", percent(status.power)),
        Phase::Casted => "Waiting for a bite",
        Phase::Shake => "Shaking",
        Phase::Fishing => return format!("Reeling{}", percent(status.progress)),
        Phase::Done => "Finishing the catch",
    };
    text.to_string()
}

#[cfg(feature = "dev-tools")]
pub fn dry_run(seconds: u64) -> Result<(), String> {
    timed_run(seconds, Deps::dry)
}

#[cfg(feature = "dev-tools")]
pub fn live_run(seconds: u64) -> Result<(), String> {
    timed_run(seconds, Deps::live)
}

#[cfg(feature = "dev-tools")]
/// Runs a worker without the GUI for a fixed time and prints what it sees.
fn timed_run(seconds: u64, deps: fn() -> Deps) -> Result<(), String> {
    let dir = settings::default_dir();
    applog::init(&dir).map_err(|error| error.to_string())?;
    let handle = spawn_with(Settings::load_from(&dir), Box::new(|| {}), deps);
    let started = Instant::now();
    let mut last_second = None;
    while started.elapsed() < Duration::from_secs(seconds) {
        let elapsed = started.elapsed();
        let new_second = last_second.replace(elapsed.as_secs()) != Some(elapsed.as_secs());
        if new_second {
            let _ = handle.commands.send(Command::Start);
        }
        let snapshot = handle.snapshot.lock().map_or_else(|poisoned| poisoned.into_inner().clone(), |shared| shared.clone());
        if new_second || snapshot.status.reel.is_some() {
            println!("{}", run_line(elapsed, &snapshot));
        }
        thread::sleep(RUN_SAMPLE);
    }
    let _ = handle.commands.send(Command::Stop);
    Ok(())
}

#[cfg(any(test, feature = "dev-tools"))]
fn run_line(elapsed: Duration, snapshot: &Snapshot) -> String {
    let rod = snapshot.rod.as_deref().unwrap_or("no rod read");
    let mut line = format!("{:>6.1}s | {} | {} | rod: {rod}", elapsed.as_secs_f64(), status_line(snapshot), offsets_line(&snapshot.offsets));
    if let Some(reel) = snapshot.status.reel {
        let view = format!(" | reel fish {:.3} bar {:.3} width {:.3} destination {:.3}", reel.fish, reel.bar_center, reel.bar_width, reel.destination);
        line.push_str(&view);
    }
    line
}

/// Asks the offsets sources for one build. Injected so tests never touch the network.
type Fetcher = Arc<dyn Fn(&str, &SourceOptions) -> Fetch + Send + Sync>;

/// Reads the world state of Roblox `pid` once. Runs on a thread of its own. Injected so tests read no process.
type WorldReader = Arc<dyn Fn(u32, &Offsets) -> Option<WorldState> + Send + Sync>;

/// Everything outside the worker that it acts on.
struct Deps {
    input: Box<dyn InputSink>,
    wheel: Box<dyn WheelSink>,
    /// Where `catches.csv` goes. None writes no file.
    catches_dir: Option<PathBuf>,
    /// Where Roblox writes its logs: the player's folder and the Microsoft Store app's.
    roblox_logs: Vec<PathBuf>,
    fetch: Fetcher,
    world: WorldReader,
    /// Where Discord messages go.
    discord: Box<dyn Outbox>,
}

impl Deps {
    fn live() -> Deps {
        Deps {
            input: Box::new(ArmedSink { inner: SendInputSink, pressed: false }),
            wheel: Box::new(SendWheel),
            catches_dir: Some(settings::default_dir()),
            roblox_logs: roblox_log_dirs(),
            fetch: Arc::new(offsets::fetch_with),
            world: Arc::new(world::read_live),
            discord: Box::new(Pinger::default()),
        }
    }

    #[cfg(feature = "dev-tools")]
    fn dry() -> Deps {
        Deps { input: Box::new(DrySink), wheel: Box::new(DryWheel), catches_dir: None, discord: Box::new(DryOutbox), ..Deps::live() }
    }
}

/// `%LOCALAPPDATA%\Roblox\logs`, and the Microsoft Store Roblox's
/// `%LOCALAPPDATA%\Packages\ROBLOXCORPORATION.ROBLOX_*\LocalState\logs` when it is installed.
fn roblox_log_dirs() -> Vec<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let mut dirs = vec![local.join("Roblox").join("logs")];
    if let Ok(packages) = std::fs::read_dir(local.join("Packages")) {
        let store = packages
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase().starts_with("robloxcorporation.roblox_"))
            .map(|entry| entry.path().join("LocalState").join("logs"));
        dirs.extend(store);
    }
    dirs
}

/// Passes a mouse-up on only after this app has pressed the button at least once.
/// Opening and closing the app without ever starting the macro then sends nothing to Windows.
struct ArmedSink<S: InputSink> {
    inner: S,
    pressed: bool,
}

impl<S: InputSink> InputSink for ArmedSink<S> {
    fn mouse_left_down(&mut self) -> Result<(), InputError> {
        self.pressed = true;
        self.inner.mouse_left_down()
    }

    fn mouse_left_up(&mut self) -> Result<(), InputError> {
        if self.pressed { self.inner.mouse_left_up() } else { Ok(()) }
    }

    fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
        self.inner.tap_key(key)
    }

    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        self.inner.key_down(key)
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        self.inner.key_up(key)
    }

    fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        self.inner.move_cursor(to)
    }

    fn glide_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        self.inner.glide_cursor(to)
    }

    fn type_text(&mut self, text: &str) -> Result<(), InputError> {
        self.inner.type_text(text)
    }
}

#[cfg(feature = "dev-tools")]
/// Logs what it would send and sends nothing.
struct DrySink;

#[cfg(feature = "dev-tools")]
impl InputSink for DrySink {
    fn mouse_left_down(&mut self) -> Result<(), InputError> {
        log::info!("dry run: would hold the left mouse button");
        Ok(())
    }

    fn mouse_left_up(&mut self) -> Result<(), InputError> {
        log::info!("dry run: would release the left mouse button");
        Ok(())
    }

    fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
        log::info!("dry run: would press {key:?}");
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), InputError> {
        log::info!("dry run: would type {text:?}");
        Ok(())
    }

    fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        log::info!("dry run: would move the cursor to {}, {}", to.x, to.y);
        Ok(())
    }
}

/// Stands in for the game and its window while Roblox is not attached. Every read is a fault.
struct Absent;

const NO_ROBLOX: ReadFault = ReadFault::Gone("Roblox");

impl FishingGame for Absent {
    fn check_session(&mut self) -> Result<(), ReadFault> {
        Err(NO_ROBLOX)
    }

    fn power_percent(&mut self) -> Result<PowerRead, ReadFault> {
        Err(NO_ROBLOX)
    }

    fn forget_power_bar(&mut self) {}

    fn reel(&mut self) -> Result<ReelState, ReadFault> {
        Err(NO_ROBLOX)
    }

    fn shake_button(&mut self) -> Result<Option<ShakeButton>, ReadFault> {
        Err(NO_ROBLOX)
    }

    fn is_tool_equipped(&mut self) -> Option<bool> {
        None
    }

    fn is_rod_equipped(&mut self) -> Option<bool> {
        None
    }
}

impl harpoon::HarpoonGame for Absent {
    fn viewport(&mut self) -> Option<(f32, f32)> {
        None
    }

    fn view_matrix(&mut self) -> Option<[f32; 16]> {
        None
    }

    fn roaming_fish(&mut self) -> Vec<harpoon::RoamingFish> {
        Vec::new()
    }

    fn gun(&mut self) -> harpoon::Gun {
        harpoon::Gun::Unknown
    }

    fn minigame_open(&mut self) -> bool {
        false
    }

    fn pull(&mut self) -> Option<harpoon::Pull> {
        None
    }

    fn progress(&mut self) -> Option<f32> {
        None
    }
}

impl GameWindow for Absent {
    fn client_rect(&self) -> Option<ClientRect> {
        None
    }

    fn is_foreground(&self) -> bool {
        false
    }

    fn cursor(&self) -> Option<ScreenPoint> {
        None
    }
}

/// The memory game as the macro reads it, keeping the Noiseform state of the last reel read for the GUI.
/// It lives for one macro call. What the game remembered for that call is dropped with it.
struct Tap<'a> {
    memory: &'a mut MemoryGame,
    beams: &'a mut Option<BeamSnapshot>,
}

impl Drop for Tap<'_> {
    fn drop(&mut self) {
        self.memory.end_tick();
    }
}

impl FishingGame for Tap<'_> {
    fn check_session(&mut self) -> Result<(), ReadFault> {
        self.memory.check_session()
    }

    fn power_percent(&mut self) -> Result<PowerRead, ReadFault> {
        self.memory.power_percent()
    }

    fn forget_power_bar(&mut self) {
        self.memory.forget_power_bar();
    }

    fn reel(&mut self) -> Result<ReelState, ReadFault> {
        let reel = self.memory.reel();
        *self.beams = reel.as_ref().ok().and_then(|state| state.bars.as_ref()?.beams.clone());
        reel
    }

    fn shake_button(&mut self) -> Result<Option<ShakeButton>, ReadFault> {
        self.memory.shake_button()
    }

    fn is_tool_equipped(&mut self) -> Option<bool> {
        self.memory.is_tool_equipped()
    }

    fn is_rod_equipped(&mut self) -> Option<bool> {
        self.memory.is_rod_equipped()
    }
}

/// The custom offsets address as the worker may use it. The settings field sends every keystroke,
/// so a changed address counts only once it has stayed the same for `URL_SETTLE`.
struct SettledUrl {
    settled: String,
    latest: String,
    changed: Instant,
}

impl SettledUrl {
    fn new(url: &str, now: Instant) -> Self {
        Self { settled: url.to_string(), latest: url.to_string(), changed: now }
    }

    fn offer(&mut self, url: &str, now: Instant) {
        if self.latest != url {
            self.latest = url.to_string();
            self.changed = now;
        }
    }

    /// The address to ask: the settled one, and only when it is an http or https address.
    fn usable(&mut self, now: Instant) -> String {
        if self.settled != self.latest && now.saturating_duration_since(self.changed) >= URL_SETTLE {
            self.settled.clone_from(&self.latest);
        }
        let url = self.settled.trim();
        let is_web = url.starts_with("https://") || url.starts_with("http://");
        if is_web { url.to_string() } else { String::new() }
    }
}

/// The offsets chosen for one build.
#[derive(Clone)]
struct Answer {
    build: String,
    table: Offsets,
    feed: Value,
    origin: Origin,
    /// The feed is already in the saved file.
    saved: bool,
}

/// A request to the offsets sources that a background thread is working on.
struct Pending {
    build: String,
    reply: Receiver<Fetch>,
}

/// Failed probes of one build and when to try it next.
struct ProbeRetry {
    build: String,
    failed: u32,
    failed_in_game: u32,
    next_try: Instant,
}

/// One failed probe.
struct FailedProbe<'a> {
    build: &'a str,
    reason: &'a str,
    /// A game was joined, so the failure is not just Roblox still loading.
    in_game: bool,
}

/// What an attach attempt needs to get offsets.
struct Ask<'a> {
    build: &'a str,
    options: SourceOptions,
    fetch: &'a Fetcher,
}

enum Polled {
    Answered(Fetch),
    Waiting,
    Nothing,
}

fn probe_wait(failed: u32) -> Duration {
    let index = failed.saturating_sub(1) as usize;
    PROBE_WAITS.get(index).copied().unwrap_or(PROBE_WAIT_LATER)
}

/// Whether an automatic request to the offsets sources may be made now.
fn may_request(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= AUTO_RETRY_GAP)
}

/// Looking for a new build's offsets in the running game.
#[derive(Default)]
struct FinderDesk {
    /// The last offsets of another build that were tried for this one, for their layout.
    layout: Option<Answer>,
    next_try: Option<Instant>,
}

impl FinderDesk {
    /// Offsets of another build whose layout may still hold for `build`: the ones just tried, else those saved
    /// on this PC once no site has any.
    fn layout_for(&self, build: &str, status: &OffsetsStatus, saved: impl FnOnce() -> Option<serde_json::Value>) -> Option<Answer> {
        if let Some(tried) = self.layout.as_ref().filter(|answer| answer.build == build) {
            return Some(tried.clone());
        }
        if !matches!(status, OffsetsStatus::WaitingForBuild { build: of } if of == build) {
            return None;
        }
        let feed = saved()?;
        let from = offsets::feed_version(&feed)?.to_string();
        let feed = offsets::borrowed(feed, build, &from);
        let table = offsets::flatten(&feed).ok()?;
        Some(Answer { build: build.to_string(), table, feed, origin: Origin::Found, saved: true })
    }
}

/// Everything the worker knows about offsets.
struct OffsetsDesk {
    status: OffsetsStatus,
    answer: Option<Answer>,
    pending: Option<Pending>,
    last_request: Option<Instant>,
    last_retry_press: Option<Instant>,
    retry_asked: bool,
    probe: Option<ProbeRetry>,
    /// The build the rejected list is for.
    rejected_build: String,
    /// Ids of the sources whose feed did not fit that build.
    rejected: Vec<String>,
    /// The next request goes to a different source, so it need not wait for the automatic gap.
    skip_gap: bool,
}

impl OffsetsDesk {
    fn new() -> Self {
        Self {
            status: OffsetsStatus::Unknown,
            answer: None,
            pending: None,
            last_request: None,
            last_retry_press: None,
            retry_asked: false,
            probe: None,
            rejected_build: String::new(),
            rejected: Vec::new(),
            skip_gap: false,
        }
    }

    /// Whether a failed probe of this build is still waiting for its next try.
    fn probe_is_waiting(&self, build: &str, now: Instant) -> bool {
        self.probe.as_ref().is_some_and(|probe| probe.build == build && now < probe.next_try)
    }

    /// Forgets what is known about one build, so its offsets are asked for again.
    fn forget_build(&mut self, build: &str) {
        self.answer = self.answer.take().filter(|answer| answer.build != build);
        self.probe = self.probe.take().filter(|probe| probe.build != build);
        if self.rejected_build == build {
            self.rejected.clear();
        }
        let about_it = match &self.status {
            OffsetsStatus::Unknown => false,
            OffsetsStatus::Fetching { build: of }
            | OffsetsStatus::Ok { build: of, .. }
            | OffsetsStatus::WaitingForBuild { build: of }
            | OffsetsStatus::Offline { build: of }
            | OffsetsStatus::Checking { build: of }
            | OffsetsStatus::DontFit { build: of } => of == build,
        };
        if about_it {
            self.status = OffsetsStatus::Unknown;
        }
    }

    /// Takes a Retry press: everything known is forgotten. True when there was one.
    fn take_retry(&mut self) -> bool {
        if !self.retry_asked {
            return false;
        }
        self.retry_asked = false;
        self.answer = None;
        self.status = OffsetsStatus::Unknown;
        self.rejected.clear();
        true
    }

    /// The options of the next request: the user's, plus the sources rejected for this build.
    fn request_options(&self, options: SourceOptions) -> SourceOptions {
        SourceOptions { rejected: self.rejected.clone(), ..options }
    }

    /// The offsets for a build, when there are any right now. May start a request in the background.
    fn offsets_for(&mut self, now: Instant, ask: Ask) -> Option<Answer> {
        let manual = self.take_retry();
        if self.rejected_build != ask.build {
            self.rejected.clear();
            self.rejected_build = ask.build.to_string();
        }
        let given_up = matches!(&self.status, OffsetsStatus::DontFit { build } if build == ask.build);
        if given_up && !manual {
            return None;
        }
        if let Some(answer) = self.answer.as_ref().filter(|answer| answer.build == ask.build) {
            return Some(answer.clone());
        }
        match self.poll(ask.build) {
            Polled::Answered(fetched) => self.settle(ask.build, fetched),
            Polled::Waiting => {
                self.status = OffsetsStatus::Fetching { build: ask.build.to_string() };
                None
            }
            Polled::Nothing => {
                if manual || self.skip_gap || may_request(self.last_request, now) {
                    self.request(now, ask);
                }
                None
            }
        }
    }

    /// Looks at the request in flight. One for another build is dropped.
    fn poll(&mut self, build: &str) -> Polled {
        let Some(pending) = self.pending.take().filter(|pending| pending.build == build) else {
            return Polled::Nothing;
        };
        match pending.reply.try_recv() {
            Ok(fetched) => Polled::Answered(fetched),
            Err(TryRecvError::Empty) => {
                self.pending = Some(pending);
                Polled::Waiting
            }
            Err(TryRecvError::Disconnected) => Polled::Answered(Fetch::Unreachable("the offsets request ended without an answer".into())),
        }
    }

    fn request(&mut self, now: Instant, ask: Ask) {
        let (answer, reply) = mpsc::channel();
        let options = self.request_options(ask.options);
        let fetch = Arc::clone(ask.fetch);
        let build = ask.build.to_string();
        thread::spawn(move || {
            let _ = answer.send(fetch(&build, &options));
        });
        self.skip_gap = false;
        self.last_request = Some(now);
        self.pending = Some(Pending { build: ask.build.to_string(), reply });
        self.status = OffsetsStatus::Fetching { build: ask.build.to_string() };
    }

    /// Chooses between what was fetched and the copies on this PC.
    fn settle(&mut self, build: &str, fetched: Fetch) -> Option<Answer> {
        let sources = Sources { fetched, saved: offsets::read_saved(), bundled: offsets::bundled() };
        let build = build.to_string();
        match offsets::choose(&build, sources) {
            Choice::Use { offsets: table, feed, origin } => {
                if let Some(source) = offsets::feed_source(&feed).filter(|_| origin == Origin::Api) {
                    log::info!("Offsets source: {source}");
                }
                if let Some(public) = offsets::feed_borrowed_from(&feed).filter(|_| origin == Origin::Api) {
                    log::info!("No offsets for build {build}; trying those of the public build {public}");
                }
                self.status = OffsetsStatus::Ok { build: build.clone(), origin };
                let answer = Answer { build, table, feed, origin, saved: origin != Origin::Api };
                self.answer = Some(answer.clone());
                Some(answer)
            }
            Choice::WaitingForBuild => {
                log::info!("Offsets for build {build} are not published yet");
                self.status = OffsetsStatus::WaitingForBuild { build };
                None
            }
            Choice::Offline(reason) => {
                log::warn!("Offsets for build {build} unavailable: {reason}");
                self.status = OffsetsStatus::Offline { build };
                None
            }
        }
    }

    /// Counts a failed probe and says what the attach status becomes.
    fn probe_failed(&mut self, now: Instant, failure: FailedProbe) -> AttachStatus {
        let fresh = ProbeRetry { build: failure.build.to_string(), failed: 0, failed_in_game: 0, next_try: now };
        let mut probe = self.probe.take().filter(|probe| probe.build == failure.build).unwrap_or(fresh);
        probe.failed += 1;
        probe.failed_in_game += u32::from(failure.in_game);
        log::warn!("Offsets for build {} failed the probe (try {}): {}", failure.build, probe.failed, failure.reason);
        if probe.failed_in_game < PROBE_GIVE_UP {
            probe.next_try = now + probe_wait(probe.failed);
            self.probe = Some(probe);
            self.status = OffsetsStatus::Checking { build: failure.build.to_string() };
            return AttachStatus::CheckingOffsets;
        }
        self.give_up(failure.build)
    }

    /// The offsets do not fit. A downloaded feed's source is rejected and the next source is asked at once.
    fn give_up(&mut self, build: &str) -> AttachStatus {
        if self.rejected_build != build {
            self.rejected.clear();
            self.rejected_build = build.to_string();
        }
        let downloaded = self.answer.take().filter(|answer| answer.origin == Origin::Api);
        let source = downloaded.as_ref().and_then(|answer| offsets::feed_source(&answer.feed)).map(str::to_string);
        match source.filter(|id| !self.rejected.contains(id)) {
            Some(id) => {
                self.rejected.push(id);
                self.status = OffsetsStatus::Unknown;
                self.skip_gap = true;
                AttachStatus::WaitingForOffsets
            }
            None => {
                self.status = OffsetsStatus::DontFit { build: build.to_string() };
                AttachStatus::OffsetsDontFit
            }
        }
    }

    fn mark_saved(&mut self) {
        if let Some(answer) = self.answer.as_mut() {
            answer.saved = true;
        }
    }
}

/// A catch row waiting for its fish info.
struct Waiting {
    record: CatchRecord,
    /// When the row is written as it is.
    due: Instant,
    reel_started: Instant,
}

/// What one look at the game showed about the fish.
struct Seen {
    /// The reel's special traits, when a reel is up.
    traits: Option<Vec<String>>,
    announcements: Vec<Announcement>,
}

/// Catch rows on their way to the file.
#[derive(Default)]
struct Catches {
    watch: FishWatch,
    reel_started: Option<Instant>,
    waiting: Vec<Waiting>,
    last_read: Option<Instant>,
}

impl Catches {
    fn reel_started(&mut self, now: Instant) {
        self.watch.reel_started();
        self.reel_started = Some(now);
    }

    fn queue(&mut self, now: Instant, record: CatchRecord) {
        let reel_started = self.reel_started.take().unwrap_or_else(|| now.checked_sub(record.duration).unwrap_or(now));
        self.waiting.push(Waiting { record, due: now + CATCH_GIVE_UP, reel_started });
    }

    /// Whether the fish should be read now. Answering yes counts as a read.
    fn read_is_due(&mut self, now: Instant) -> bool {
        if self.last_read.is_some_and(|last| now.saturating_duration_since(last) < FISH_READ_GAP) {
            return false;
        }
        self.last_read = Some(now);
        true
    }

    /// Takes what was seen and returns the caught rows that got their fish info from it. Lost rows never claim.
    fn observe(&mut self, now: Instant, seen: Seen) -> Vec<CatchRecord> {
        if let Some(traits) = seen.traits {
            self.watch.add_traits(traits);
        }
        self.watch.observe(seen.announcements, now);
        let mut complete = Vec::new();
        for mut row in std::mem::take(&mut self.waiting) {
            let message = if row.record.success { self.watch.claim(row.reel_started) } else { None };
            match message {
                Some(message) => {
                    message.fill(&mut row.record.fish);
                    complete.push(row.record);
                }
                None => self.waiting.push(row),
            }
        }
        complete
    }

    /// The rows whose wait is over.
    fn take_due(&mut self, now: Instant) -> Vec<CatchRecord> {
        let (due, waiting) = std::mem::take(&mut self.waiting).into_iter().partition(|row| row.due <= now);
        self.waiting = waiting;
        due.into_iter().map(|row| row.record).collect()
    }
}

/// What a catch row takes from the worker.
struct RowContext<'a> {
    config: &'a str,
    rod: Option<&'a str>,
    traits: String,
}

/// The catch row of a reel end. No other event makes one.
fn catch_row(event: &MacroEvent, context: RowContext) -> Option<CatchRecord> {
    let MacroEvent::ReelEnded { success, duration, shake } = event else {
        return None;
    };
    Some(CatchRecord {
        timestamp: applog::local_timestamp(),
        fish: FishInfo { mutation: Some(context.traits), ..FishInfo::default() },
        duration: *duration,
        success: *success,
        config: context.config.to_string(),
        rod: context.rod.map(str::to_string),
        shake: shake.map(ShakeTiming::to_record),
    })
}

/// The catch row of a harpoon hunt: the fish by name, the config "Harpoon", no rod and no shake.
fn harpoon_row(model: &str, success: bool, duration: Duration) -> CatchRecord {
    CatchRecord {
        timestamp: applog::local_timestamp(),
        fish: FishInfo { name: Some(harpoon_fish_name(model).to_string()), ..FishInfo::default() },
        duration,
        success,
        config: "Harpoon".to_string(),
        rod: None,
        shake: None,
    }
}

/// A row for the log: "caught Big Cinnamon Cod, 2.5kg (3.61%) [Shiny Sparkling]". Empty fields are left out.
fn row_log_line(record: &CatchRecord) -> String {
    let known = |field: &Option<String>| field.clone().filter(|text| !text.is_empty());
    let mut line = String::from(if record.success { "caught" } else { "lost" });
    if let Some(name) = known(&record.fish.name) {
        line.push_str(&format!(" {name}"));
    }
    if let Some(weight) = known(&record.fish.weight) {
        line.push_str(&format!(", {weight}"));
    }
    if let Some(chance) = known(&record.fish.chance) {
        line.push_str(&format!(" ({chance})"));
    }
    if let Some(traits) = known(&record.fish.mutation) {
        line.push_str(&format!(" [{traits}]"));
    }
    line
}

/// Writes the watched instances of Roblox `pid` to a dump file. It attaches for itself, as every thread must.
fn write_watched(pid: u32, table: Offsets) {
    let process = match Process::attach(pid) {
        Ok(process) => process,
        Err(error) => {
            log::info!("Could not write the export: {error}");
            return;
        }
    };
    let game = Game { process, offsets: table };
    let text = explorer::export_watched(&game, &WATCHED_PATHS.map(String::from));
    let name = explorer::dump_file_name("watched", &applog::local_timestamp());
    match explorer::write_dump(&name, &text) {
        Ok(path) => log::info!("Exported watched instances to {}", path.display()),
        Err(error) => log::info!("Could not write the export: {error}"),
    }
}

/// The live status of an appraise run: "Appraising · 3 tries · 417 C$ · last Glossy Trout".
fn appraise_line(task: &appraise::Task) -> String {
    let last = task.last().map(|fish| format!(" \u{b7} last {fish}")).unwrap_or_default();
    format!("Appraising \u{b7} {} tries \u{b7} {} C$ spent{last}", task.tries(), task.spent())
}

fn config_label(name: ConfigName) -> &'static str {
    name.label()
}

fn event_line(event: &MacroEvent) -> String {
    match event {
        MacroEvent::CastStarted => "Cast started".into(),
        MacroEvent::CastReleased { power } => format!("Cast released at {power:.1} %"),
        MacroEvent::CastTimedOut => "Cast timed out".into(),
        MacroEvent::ShakeStarted => "Shake started".into(),
        MacroEvent::ReelStarted => "Reel started".into(),
        MacroEvent::ReelEnded { success: true, duration, .. } => format!("Reel ended: caught after {:.1} s", duration.as_secs_f64()),
        MacroEvent::ReelEnded { success: false, duration, .. } => format!("Reel ended: lost after {:.1} s", duration.as_secs_f64()),
        MacroEvent::Paused => "Paused: Roblox is not the active window".into(),
        MacroEvent::Resumed => "Resumed".into(),
        MacroEvent::Stopped(reason) => format!("Macro stopped: {reason}"),
    }
}

/// Hunt Detect: the world read in flight, when the next one is due, and what is known of the world.
struct Scout {
    pending: Option<Receiver<Option<WorldState>>>,
    due: Instant,
    watch: WorldWatch,
    /// The known state in one line, for the GUI.
    line: Option<Arc<str>>,
    /// The known state field by field, for the GUI.
    state: Option<Arc<WorldState>>,
}

impl Scout {
    fn new(now: Instant) -> Self {
        Self { pending: None, due: now, watch: WorldWatch::default(), line: None, state: None }
    }

    /// Forgets the world: Roblox is gone or another server was joined. A read in flight is dropped.
    fn reset(&mut self, now: Instant) {
        *self = Self::new(now);
    }
}

/// The rarest catch of the session.
struct Rarest {
    odds: f64,
    label: String,
}

/// What a feeding run that ended leaves behind.
#[derive(Clone, Copy)]
struct Fed {
    /// False for a run that only closed a window left open.
    feed_run: bool,
}

/// The start that follows a stop on a fault, such as one memory value that stayed unreadable: it ended a night's run
/// on 2026-12-22 although the game went on.
#[derive(Default)]
struct Resume {
    /// When to start again. None: nothing is to be started.
    at: Option<Instant>,
    /// When the last fault stopped a run, and how many did so in a row.
    stopped: Option<Instant>,
    row: usize,
}

impl Resume {
    /// Whether a run stopped for `reason` starts again. Not after the player left Fisch, who may not want it to go
    /// on wherever they come back, and not after an internal error.
    fn follows(reason: &StopReason) -> bool {
        matches!(reason, StopReason::Fault(why) if !why.contains("not in Fisch") && !why.contains("internal error"))
    }

    /// Takes in a stop on a fault and returns the wait until the start.
    fn plan(&mut self, now: Instant) -> Duration {
        let well = self.stopped.is_none_or(|last| now.saturating_duration_since(last) >= RESUME_WELL);
        self.row = if well { 0 } else { self.row + 1 };
        let wait = RESUME_WAITS[self.row.min(RESUME_WAITS.len() - 1)];
        self.stopped = Some(now);
        self.at = Some(now + wait);
        wait
    }
}

/// Auto rod recharge: the rod's Power as last read, the run under way, and when a failed run may go again.
#[derive(Default)]
struct Recharge {
    power: Option<f32>,
    task: Option<recharge::Task>,
    retry_at: Option<Instant>,
}

/// The rod swapper: the run under way, whose turn it is, what the Equipment Bag says is equipped,
/// and when a failed run may go again.
#[derive(Default)]
struct RodSwap {
    task: Option<rodswap::Task>,
    picker: rodswap::Picker,
    /// The rod the rules want and the rule that wants it, as last worked out.
    wanted: Option<rodswap::Pick>,
    /// When the cards were last read.
    cards_read: Option<Instant>,
    /// Since when the world has been read without a gap.
    world_since: Option<Instant>,
    /// When the last swap landed, and the place of the rule that asked for it.
    dwell: Option<(Instant, usize)>,
    /// The rod of the last failed swaps and how many failed in a row.
    failures: Option<(String, u32)>,
    /// Rods whose swaps failed too often: their rules are left alone until the next Start.
    blocked: Vec<String>,
    /// The rod whose Equipment Bag card says [Equipped], at the last read.
    equipped: Option<String>,
    /// The rods the Equipment Bag lists, at the last read.
    owned: Vec<String>,
    retry_at: Option<Instant>,
}

/// The aquarium feeding run and when it may happen.
/// Auto Totem: the run in progress and when the next one is due.
#[derive(Default)]
struct Totems {
    task: Option<totem::Task>,
    /// What is known about each totem of the list, by its name in lower case. Kept across reorders.
    keepers: std::collections::BTreeMap<String, Keeper>,
    /// The totem the run in progress uses, or the next run will.
    current: Option<String>,
    /// The world read just before the run in progress, to learn the totem's effect from.
    before: Option<WorldState>,
}

struct Feeding {
    task: Option<Task>,
    schedule: Schedule,
    /// A catch has ended since the last attempt. A run starts only after a catch.
    catch_ready: bool,
    /// A run may have left its window open. Until then a late opening is watched for.
    watch_until: Option<Instant>,
    /// The diagnostic file of the open window, written at most once per app run.
    dump: DumpFile,
}

/// How long the macro has run: finished runs plus the one in progress.
#[derive(Default)]
struct Runtime {
    finished: Duration,
    started: Option<Instant>,
}

impl Runtime {
    fn begin(&mut self, now: Instant) {
        self.started = Some(now);
    }

    fn end(&mut self, now: Instant) {
        if let Some(started) = self.started.take() {
            self.finished += now.saturating_duration_since(started);
        }
    }

    fn total(&self, now: Instant) -> Duration {
        self.finished + self.started.map_or(Duration::ZERO, |started| now.saturating_duration_since(started))
    }
}

/// Measures the tick interval of the fast loop, one minute at a time.
#[derive(Default)]
struct TickMeter {
    window_started: Option<Instant>,
    ticks: u32,
}

impl TickMeter {
    /// Counts a tick. Once a minute it returns the average interval of that minute.
    fn tick(&mut self, now: Instant) -> Option<Duration> {
        let Some(started) = self.window_started else {
            self.window_started = Some(now);
            return None;
        };
        self.ticks += 1;
        let elapsed = now.saturating_duration_since(started);
        if elapsed < TICK_REPORT {
            return None;
        }
        let average = elapsed / self.ticks;
        *self = Self { window_started: Some(now), ticks: 0 };
        Some(average)
    }
}

/// Holds the fine timer, the precise clock and the raised thread priority while the loop is fast, and reports
/// the measured tick interval and, in debug logs, where the tick time goes.
#[derive(Default)]
struct Pacer {
    /// Whether the loop is fast right now.
    fast: bool,
    timer: Option<FineTimer>,
    clock: Option<PreciseClock>,
    boost: Option<ThreadBoost>,
    meter: TickMeter,
    profile: TickProfile,
}

impl Pacer {
    fn fast_tick(&mut self, now: Instant) {
        if !self.fast {
            self.fast = true;
            win32::keep_full_speed();
            self.timer = FineTimer::begin();
            self.boost = ThreadBoost::begin();
        }
        if let Some(average) = self.meter.tick(now) {
            let (average, target) = (average.as_secs_f64() * 1000.0, TICK.as_secs_f64() * 1000.0);
            log::info!("Tick interval: {average:.2} ms on average over the last minute (target {target:.2} ms)");
        }
    }

    fn idle(&mut self) {
        *self = Self::default();
    }

    /// Waits for a command until `deadline`: precisely while the loop is fast, plainly otherwise.
    fn wait(&mut self, deadline: Instant, inbox: &Receiver<Command>) -> Result<Command, RecvTimeoutError> {
        if !self.fast {
            return inbox.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        pace::wait_until(self.clock.get_or_insert_with(PreciseClock::new), deadline, inbox)
    }

    /// Counts what a fast tick cost; the breakdown goes to the debug log once a minute.
    fn record(&mut self, now: Instant, sample: TickSample) {
        if self.fast
            && let Some(line) = self.profile.record(now, sample)
        {
            log::debug!("{line}");
        }
    }
}

/// The attached Roblox process.
struct Link {
    pid: u32,
    /// The executable Roblox runs as: the player's, or the Microsoft Store app's.
    exe: &'static str,
    build: String,
    memory: MemoryGame,
    window: Box<dyn GameWindow>,
    gui_checked: bool,
    /// GUI checks that failed in a row.
    gui_failures: u32,
    /// A downloaded feed that is saved once the GUI check has passed in Fisch.
    unsaved_feed: Option<Value>,
}

/// Where the worker publishes.
struct Outlets {
    shared: Arc<Mutex<Snapshot>>,
    repaint: Box<dyn Fn() + Send>,
}

struct Worker {
    settings: Settings,
    deps: Deps,
    outlets: Outlets,
    machine: Macro,
    /// The harpoon hunt, run instead of the macro in Harpoon mode.
    hunter: harpoon::Hunter,
    /// Proactive mode's harpoon: plays a PULL minigame the player's own shot opens.
    pull_watch: harpoon::Hunter,
    /// Why the last harpoon hunt ended.
    harpoon_stop: Option<String>,
    /// The reel settings of the controller the macro has.
    reel_in_use: ReelSettings,
    link: Option<Link>,
    attach: AttachStatus,
    desk: OffsetsDesk,
    url: SettledUrl,
    /// The Roblox log says a game is joined.
    game_joined: bool,
    finder: FinderDesk,
    log: LogFollower,
    slow_due: Instant,
    /// The build the Roblox log named, for a Roblox folder with no build name.
    log_build: Option<String>,
    rod: RodTracker,
    /// The rod profile in use, as logged: "Castbound (perfect catch on, attacks only deadly)". `None` when no
    /// profile applies to the rod in hand.
    rod_profile: Option<String>,
    enchants: Vec<Enchant>,
    rod_stats: Vec<(String, String)>,
    /// When the enchants and stats were last read.
    gear_read: Option<Instant>,
    extras: ReelExtras,
    beams: Option<BeamSnapshot>,
    note: Option<String>,
    runtime: Runtime,
    /// Whose turn it is between two catches. Only the aquarium asks for one so far.
    chores: Arbiter,
    feeding: Feeding,
    /// When the reel under way has its GUI written down, in deep logs.
    reel_snaps: reeltrace::SnapshotSchedule,
    /// `MISSED_STRIKES` when the last reel trace was written.
    missed_strikes: u32,
    totems: Totems,
    /// The auto enchant run, while it rolls.
    enchanting: Option<enchant::Task>,
    /// Owner build: a chore run by hand from the Rod tab while the macro is stopped.
    testing: Option<TestRun>,
    /// The auto appraise run, while it pays the Appraiser.
    appraising: Option<appraise::Task>,
    /// The status line of the last appraise run, kept after it ends.
    appraise_status: Option<String>,
    /// The last appraise ending logged and when, so the same failure is not logged many times a second.
    appraise_logged: Option<(String, Instant)>,
    recharge: Recharge,
    rod_swap: RodSwap,
    catches: Catches,
    stats: SessionStats,
    recent: RecentCatches,
    scout: Scout,
    rarest: Option<Rarest>,
    last_repaint: Option<Instant>,
    /// Balances the Nuke minigame whenever it is on screen. It goes before everything else.
    nuke: nuke::Balancer,
    /// The start that follows a stop on a fault.
    resume: Resume,
    /// The last catch or start of this run, and whether its stall was told.
    alive: Option<(Instant, bool)>,
    /// Proactive mode is on (F1 or Start in Proactive mode): casts made by hand are taken over.
    watching: bool,
    /// A cast may be taken over. Off after a hand-back until neither the shake nor the reel shows, so a cast that
    /// was handed back is not taken over again at once.
    armed: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.deps.input.mouse_left_up();
    }
}

impl Worker {
    fn new(settings: Settings, deps: Deps, outlets: Outlets) -> Self {
        let now = Instant::now();
        let config = settings.active_config().clone();
        let reel_in_use = config.reel;
        Self {
            machine: Macro::new(config, Box::new(AdaptiveController::new(reel_in_use))),
            hunter: harpoon::Hunter::new(HarpoonSettings::from(&settings)),
            pull_watch: harpoon::Hunter::new(HarpoonSettings::from(&settings)),
            harpoon_stop: None,
            reel_in_use,
            link: None,
            attach: AttachStatus::WaitingForRoblox,
            desk: OffsetsDesk::new(),
            url: SettledUrl::new(&settings.offsets_custom_url, now),
            game_joined: false,
            finder: FinderDesk::default(),
            log: LogFollower::new(deps.roblox_logs.clone()),
            slow_due: now,
            log_build: None,
            rod: RodTracker::new(ROD_READ_DELAY, ROD_WATCH_INTERVAL),
            rod_profile: None,
            enchants: Vec::new(),
            rod_stats: Vec::new(),
            gear_read: None,
            extras: ReelExtras::default(),
            beams: None,
            note: None,
            runtime: Runtime::default(),
            // The watch starts set: a window left open by an earlier session is closed before the first cast.
            totems: Totems::default(),
            recharge: Recharge::default(),
            rod_swap: RodSwap::default(),
            enchanting: None,
            testing: None,
            appraising: None,
            appraise_status: None,
            appraise_logged: None,
            feeding: Feeding {
                task: None,
                schedule: {
                    let mut schedule = Schedule::new(INTERVAL);
                    // The hour of the last feed is kept when the app is closed and opened again.
                    if !cfg!(test)
                        && let Some(fed) = crate::aquarium::schedule::load_last_fed(&crate::settings::default_dir())
                    {
                        schedule.resume(now, fed, std::time::SystemTime::now());
                    }
                    schedule
                },
                catch_ready: false,
                watch_until: Some(now + AQUARIUM_WATCH),
                // The dump goes next to the catches file, so a worker that writes no files writes no dump.
                dump: DumpFile::new(deps.catches_dir.as_ref().map(|dir| dir.join(explorer::DUMPS_DIR))),
            },
            chores: Arbiter::default(),
            reel_snaps: reeltrace::SnapshotSchedule::default(),
            missed_strikes: 0,
            catches: Catches::default(),
            stats: SessionStats::default(),
            recent: RecentCatches::default(),
            scout: Scout::new(now),
            rarest: None,
            last_repaint: None,
            nuke: nuke::Balancer::default(),
            resume: Resume::default(),
            alive: None,
            watching: false,
            armed: false,
            settings,
            deps,
            outlets,
        }
    }

    fn run(mut self, inbox: &Receiver<Command>) {
        for event in self.log.history() {
            self.on_log_event(Instant::now(), event);
        }
        let mut deadline = Instant::now();
        let mut pacer = Pacer::default();
        loop {
            match pacer.wait(deadline, inbox) {
                Ok(command) => {
                    if self.on_command(Instant::now(), command).is_break() {
                        break;
                    }
                    deadline = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    let (reads, read_time) = process::read_tally();
                    self.step(now);
                    let interval = self.pace(&mut pacer, now);
                    let after = Instant::now();
                    let (reads_after, read_time_after) = process::read_tally();
                    let next = next_deadline(deadline, after, interval);
                    let sample = TickSample {
                        late: now.saturating_duration_since(deadline),
                        work: after.saturating_duration_since(now),
                        reads: reads_after - reads,
                        read_time: read_time_after.saturating_sub(read_time),
                        overran: next == after,
                    };
                    pacer.record(now, sample);
                    deadline = next;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let now = Instant::now();
        self.guarded(now, |worker| worker.shut_down(now));
    }

    /// The period of the loop right now. It stays fast while a refused mouse release is being retried.
    fn pace(&self, pacer: &mut Pacer, now: Instant) -> Duration {
        let chore = self.feeding.task.is_some() || self.totems.task.is_some() || self.recharge.task.is_some() || self.rod_swap.task.is_some();
        if self.is_running() || chore || self.machine.is_mouse_down() || self.nuke.is_active() {
            pacer.fast_tick(now);
            if self.machine.status().reel.is_some() { REEL_TICK } else { TICK }
        } else if self.link.is_some() && self.settings.auto_nuke_balance {
            pacer.idle();
            NUKE_WATCH
        } else {
            pacer.idle();
            IDLE
        }
    }

    /// Ends an enchant run without a note: the button goes up and nothing more is clicked.
    fn drop_enchant(&mut self, now: Instant) {
        if let Some(mut task) = self.enchanting.take() {
            task.release(&mut *self.deps.input);
            log::info!("Auto enchant ended after {} rolls", task.rolls());
            self.runtime.end(now);
        }
    }

    /// Ends an appraise run without a note: the button goes up and nothing more is clicked.
    fn drop_appraise(&mut self, now: Instant) {
        if let Some(mut task) = self.appraising.take() {
            task.release(&mut *self.deps.input);
            log::info!("Auto appraise ended after {} tries, {} C$", task.tries(), task.spent());
            self.runtime.end(now);
        }
    }

    fn shut_down(&mut self, now: Instant) {
        if let Some(event) = self.nuke.cancel(now, &mut *self.deps.input) {
            self.on_nuke_event(now, event);
        }
        self.drop_enchant(now);
        self.drop_appraise(now);
        self.cancel_rod_swap("the app closed");
        self.stop_watching(now, StopReason::User);
        self.drop_feeding(now);
        self.stop_macro(now, StopReason::User);
        self.stop_hunter(now, StopReason::User);
        for row in std::mem::take(&mut self.catches.waiting) {
            self.write_row(row.record);
        }
        self.publish(now);
    }

    fn is_running(&self) -> bool {
        self.testing.is_some()
            || self.machine.status().phase != Phase::Off
            || self.hunter.is_running()
            || self.enchanting.is_some()
            || self.appraising.is_some()
            || self.watching
    }

    /// One step of the loop. A panic inside it stops the macro and the step still publishes.
    fn step(&mut self, now: Instant) {
        self.guarded(now, |worker| worker.work(now));
        self.publish(now);
    }

    /// Takes one command. A panic inside it is handled like one in a step, and the loop goes on.
    fn on_command(&mut self, now: Instant, command: Command) -> ControlFlow<()> {
        self.guarded(now, |worker| worker.handle(now, command)).unwrap_or(ControlFlow::Continue(()))
    }

    /// Runs one piece of the loop. None when it panicked: then the macro is stopped and the mouse released.
    fn guarded<R>(&mut self, now: Instant, job: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| job(self)));
        if outcome.is_err() {
            self.after_panic(now);
        }
        outcome.ok()
    }

    /// Leaves the worker safe after a panic: no feeding run, the macro off, the mouse up, and a note that says so.
    fn after_panic(&mut self, now: Instant) {
        log::error!("internal error, stopping the macro");
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.stop_watching(now, StopReason::Fault("internal error".into()))));
        self.watching = false;
        if self.feeding.task.take().is_some() {
            // Nothing is known about a run that broke off, so its window is watched for.
            self.feeding.watch_until = Some(now + AQUARIUM_WATCH);
        }
        self.chores.finish(Chore::Aquarium);
        if let Some(mut task) = self.totems.task.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| task.release(&mut *self.deps.input)));
        }
        self.chores.finish(Chore::Totem);
        if let Some(mut task) = self.recharge.task.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| task.release(&mut *self.deps.input)));
        }
        self.chores.finish(Chore::Recharge);
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.cancel_rod_swap("internal error")));
        if let Some(mut task) = self.rod_swap.task.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| task.release(&mut *self.deps.input)));
        }
        self.chores.finish(Chore::RodSwitch);
        if let Some(mut task) = self.enchanting.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| task.release(&mut *self.deps.input)));
        }
        if let Some(mut task) = self.appraising.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| task.release(&mut *self.deps.input)));
        }
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.nuke.cancel(now, &mut *self.deps.input)));
        let hunt = panic::catch_unwind(AssertUnwindSafe(|| self.stop_hunter(now, StopReason::Fault("internal error".into()))));
        if hunt.is_err() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| self.deps.input.mouse_left_up()));
        }
        let stop = panic::catch_unwind(AssertUnwindSafe(|| self.stop_macro(now, StopReason::Fault("internal error".into()))));
        if stop.is_err() {
            log::error!("the stop after the internal error failed too, starting over with a fresh macro");
            let config = self.settings.active_config().clone();
            self.machine = Macro::new(config, Box::new(AdaptiveController::new(self.reel_in_use)));
            self.runtime.end(now);
            let _ = panic::catch_unwind(AssertUnwindSafe(|| self.deps.input.mouse_left_up()));
        }
        self.note = Some(PANIC_NOTE.into());
    }

    /// After a stop whose mouse release Windows refused: sends the release again until it is taken.
    /// Roblox need not be in front for a release.
    fn retry_release(&mut self, now: Instant) {
        let busy = if self.watching { self.machine.is_taken_over() } else { self.is_running() };
        if busy || !self.machine.is_mouse_down() {
            return;
        }
        if self.machine.release_mouse(now, &mut *self.deps.input).is_ok() {
            log::info!("The mouse release that Windows refused went through on a retry");
        }
    }

    fn work(&mut self, now: Instant) {
        self.retry_release(now);
        self.resume_if_due(now);
        self.watch_for_stall(now);
        if self.balance_nuke(now) {
            // Everything else waits: the cast, the reel, the hunt and the chores. Only the catch rows go on.
            self.watch_fish(now);
            self.write_due_rows(now);
            return;
        }
        if self.enchanting.is_some() {
            self.advance_enchant(now);
        } else if self.appraising.is_some() {
            self.advance_appraise(now);
        } else if self.hunter.is_running() {
            self.tick_hunter(now);
        } else if self.feeding.task.is_some() {
            self.advance_feeding(now);
        } else if self.totems.task.is_some() {
            self.advance_totem(now);
        } else if self.recharge.task.is_some() {
            self.advance_recharge(now);
        } else if self.rod_swap.task.is_some() {
            self.advance_rod_swap(now);
        } else if self.testing.is_some() {
            // The run under test has ended.
            self.end_test();
        } else if self.watching {
            self.tick_watch(now);
        } else if self.is_running() && self.aquarium_window_clear(now) {
            self.tick_macro(now);
            self.start_feeding_if_due(now);
        }
        let reeling = self.is_running() && self.machine.status().reel.is_some();
        if now >= self.slow_due && (!reeling || now >= self.slow_due + SLOW_CLOCK_REEL_DEFER) {
            self.slow_due = now + SLOW_CLOCK;
            self.slow_clock(now);
        }
        self.watch_fish(now);
        self.write_due_rows(now);
        self.watch_world(now);
    }

    /// Looks for the Nuke minigame on every step while Roblox is attached, whatever else runs or not, and
    /// balances it while it is up. Returns whether it is up: then nothing else may run this step. With the
    /// setting off it reads nothing and does nothing.
    fn balance_nuke(&mut self, now: Instant) -> bool {
        let link = if self.settings.auto_nuke_balance { self.link.as_mut() } else { None };
        let Some(link) = link else {
            if let Some(event) = self.nuke.cancel(now, &mut *self.deps.input) {
                self.on_nuke_event(now, event);
            }
            return false;
        };
        let read = link.memory.nuke_minigame();
        // The end signals cost a few more reads, so only while a round is up or its result is looked for.
        let signals = if read.is_some() || self.nuke.wants_signals() { link.memory.nuke_signals() } else { None };
        let in_front = link.window.is_foreground();
        if read.is_some() && !self.nuke.is_active() {
            // Whatever held the button lets go before the first tap.
            if let Err(error) = self.machine.release_mouse(now, &mut *self.deps.input) {
                log::warn!("Nuke: the mouse release failed ({error})");
            }
        }
        for event in self.nuke.tick(now, read, signals, in_front, &mut *self.deps.input) {
            self.on_nuke_event(now, event);
        }
        self.nuke.is_active()
    }

    fn on_nuke_event(&mut self, now: Instant, event: nuke::Event) {
        match event {
            nuke::Event::Started => log::info!("Nuke minigame up: balancing it with Q and E, everything else waits"),
            nuke::Event::BadAngle => {
                log::warn!("Nuke minigame: the needle's angle reads wrong (a Roblox update may have moved it), so nothing is pressed")
            }
            nuke::Event::Ended { taps, duration, verdict } => {
                log::info!("Nuke minigame over: {}, {taps} taps in {:.1} s", verdict.describe(), duration.as_secs_f64());
                // The cast that waited starts over from the beginning.
                self.restart_cast_cycle(now);
            }
            nuke::Event::Result { verdict } => log::info!("Nuke minigame result: {}", verdict.describe()),
        }
    }

    /// Writes the rows that waited long enough for their fish info, as they are.
    fn write_due_rows(&mut self, now: Instant) {
        for row in self.catches.take_due(now) {
            self.write_row(row);
        }
    }

    fn publish(&mut self, now: Instant) {
        let mut status = self.machine.status();
        let hunting = self.hunter.is_running();
        let harpoon = (hunting || (self.settings.mode == Mode::Harpoon && status.phase == Phase::Off)).then(|| self.hunter.status());
        if harpoon.is_some() {
            status.stop_reason = self.harpoon_stop.clone();
        }
        let snapshot = Snapshot {
            attach: self.attach,
            offsets: self.desk.status.clone(),
            status,
            harpoon,
            rod: self.rod.current().map(str::to_string),
            target_fish: self.settings.target_fish.clone(),
            rod_profile: self.rod_profile.is_some(),
            enchants: self.enchants.clone(),
            rod_stats: self.rod_stats.clone(),
            runtime: self.runtime.total(now),
            stats: self.stats.clone(),
            beams: self.beams.clone(),
            world: self.scout.line.clone(),
            world_state: self.scout.state.clone(),
            note: self.note.clone(),
            chore: self.chore_line(),
            enchanting: self.enchanting.is_some(),
            appraising: self.appraising.is_some(),
            appraise_status: self.appraising.as_ref().map(appraise_line).or_else(|| self.appraise_status.clone()),
            owned_rods: self.rod_swap.owned.clone(),
            proactive: self.watching.then(|| {
                let line = if self.machine.is_taken_over() {
                    "Proactive: reeling"
                } else if self.pull_watch.in_fight() {
                    "Proactive: pulling the harpoon"
                } else {
                    "Proactive: waiting for your cast or shot"
                };
                line.to_string()
            }),
        };
        *self.outlets.shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
        if self.last_repaint.is_none_or(|last| now.saturating_duration_since(last) >= REPAINT_GAP) {
            self.last_repaint = Some(now);
            (self.outlets.repaint)();
        }
    }

    /// What a running chore is doing, for the status line.
    fn chore_line(&self) -> Option<String> {
        if self.nuke.is_active() {
            return Some(format!("Balancing the nuke \u{b7} {} presses", self.nuke.taps()));
        }
        if let Some(task) = &self.appraising {
            return Some(appraise_line(task));
        }
        if let Some(task) = &self.enchanting {
            let rod = task.rod().map(|rod| format!(" \u{b7} {rod}")).unwrap_or_default();
            return Some(format!("Enchanting \u{b7} roll {}{rod}", task.rolls() + 1));
        }
        if self.feeding.task.is_some() {
            return Some("Feeding the aquarium".into());
        }
        if self.recharge.task.is_some() {
            return Some("Recharging the rod".into());
        }
        if let Some(task) = &self.rod_swap.task {
            return Some(format!("Swapping to the {}", task.rod()));
        }
        self.totems.task.as_ref().map(|_| format!("Using the {}", self.totems.current.as_deref().unwrap_or("totem")))
    }

    /// Runs one macro call with the attached game, or with stand-ins that fault when there is none.
    fn with_io<R>(&mut self, call: impl FnOnce(&mut Macro, &mut Io) -> R) -> R {
        match self.link.as_mut() {
            Some(link) => {
                let mut tap = Tap { memory: &mut link.memory, beams: &mut self.beams };
                let mut io = Io { game: &mut tap, window: &*link.window, input: &mut *self.deps.input };
                call(&mut self.machine, &mut io)
            }
            None => {
                let mut absent = Absent;
                let mut io = Io { game: &mut absent, window: &Absent, input: &mut *self.deps.input };
                call(&mut self.machine, &mut io)
            }
        }
    }

    fn tick_macro(&mut self, now: Instant) {
        let events = self.with_io(|machine, io| machine.tick(now, io));
        self.handle_events(now, events);
        self.snapshot_reel(now);
    }

    /// Deep logs: writes the reel GUI to a dump file when a snapshot is due (at the start of the reel and about
    /// every three seconds after, three times), if the reel is still going. It runs between two ticks and costs
    /// a few milliseconds of reads.
    fn snapshot_reel(&mut self, now: Instant) {
        if !self.settings.debug_mode {
            return;
        }
        let Some((number, time)) = self.reel_snaps.due(now) else { return };
        if self.machine.status().phase != Phase::Fishing {
            return;
        }
        let Some(text) = self.link.as_mut().and_then(|link| link.memory.reel_snapshot()) else { return };
        let Some(dir) = &self.deps.catches_dir else { return };
        match reeltrace::write_snapshot(dir, &time, number, &text) {
            Ok(path) => log::info!("Reel snapshot {number} written to {}", path.display()),
            Err(error) => log::warn!("The reel snapshot could not be written: {error}"),
        }
    }

    /// Runs one hunt call with the attached game, or with stand-ins that read nothing when there is none.
    fn with_harpoon<R>(&mut self, call: impl FnOnce(&mut harpoon::Hunter, &mut harpoon::Ports) -> R) -> R {
        match self.link.as_mut() {
            Some(link) => {
                let mut ports = harpoon::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input };
                call(&mut self.hunter, &mut ports)
            }
            None => {
                let mut absent = Absent;
                let mut ports = harpoon::Ports { game: &mut absent, window: &Absent, input: &mut *self.deps.input };
                call(&mut self.hunter, &mut ports)
            }
        }
    }

    /// Runs one call of Proactive mode's harpoon with the attached game, or with stand-ins that read nothing.
    fn with_pull_watch<R>(&mut self, call: impl FnOnce(&mut harpoon::Hunter, &mut harpoon::Ports) -> R) -> R {
        match self.link.as_mut() {
            Some(link) => {
                let mut ports = harpoon::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input };
                call(&mut self.pull_watch, &mut ports)
            }
            None => {
                let mut absent = Absent;
                let mut ports = harpoon::Ports { game: &mut absent, window: &Absent, input: &mut *self.deps.input };
                call(&mut self.pull_watch, &mut ports)
            }
        }
    }

    /// Proactive mode's harpoon, every step while watching: plays a PULL minigame the player's shot opened.
    /// True while one is being played (or rested after), so no cast is looked for meanwhile.
    fn tick_pull_watch(&mut self, now: Instant) -> bool {
        if self.appraise_mode() {
            return false;
        }
        if !self.pull_watch.is_running() {
            self.pull_watch = harpoon::Hunter::new(HarpoonSettings::from(&self.settings));
            self.pull_watch.start_pull_only();
        }
        let events = self.with_pull_watch(|hunter, ports| hunter.update(now, ports));
        for event in events {
            match event {
                harpoon::Event::Caught { fish, duration } => {
                    log::info!("Proactive: harpoon caught {} after {:.0} s", harpoon_fish_name(&fish), duration.as_secs_f64());
                    self.write_row(harpoon_row(&fish, true, duration));
                }
                harpoon::Event::Lost { fish } => {
                    log::info!("Proactive: harpoon lost {}", harpoon_fish_name(&fish));
                    self.write_row(harpoon_row(&fish, false, Duration::ZERO));
                }
                // It starts again on the next step.
                harpoon::Event::Stopped(reason) => log::info!("Proactive: the harpoon watch stopped ({reason})"),
                harpoon::Event::Shot { .. } | harpoon::Event::Missed | harpoon::Event::Paused | harpoon::Event::Resumed => {}
            }
        }
        self.pull_watch.in_fight()
    }

    fn tick_hunter(&mut self, now: Instant) {
        let events = self.with_harpoon(|hunter, ports| hunter.update(now, ports));
        self.handle_harpoon_events(now, events);
    }

    fn handle_harpoon_events(&mut self, now: Instant, events: Vec<harpoon::Event>) {
        for event in events {
            match event {
                harpoon::Event::Shot { fish } => log::info!("Harpoon shot at {}", harpoon_fish_name(&fish)),
                harpoon::Event::Missed => log::info!("Harpoon missed"),
                harpoon::Event::Caught { fish, duration } => {
                    log::info!("Harpoon caught {} after {:.0} s", harpoon_fish_name(&fish), duration.as_secs_f64());
                    self.write_row(harpoon_row(&fish, true, duration));
                }
                harpoon::Event::Lost { fish } => {
                    log::info!("Harpoon lost {}", harpoon_fish_name(&fish));
                    self.write_row(harpoon_row(&fish, false, Duration::ZERO));
                }
                harpoon::Event::Paused => log::info!("Harpoon paused: Roblox is not the active window"),
                harpoon::Event::Resumed => log::info!("Harpoon resumed"),
                harpoon::Event::Stopped(reason) => self.hunt_ended(now, sentence(&reason)),
            }
        }
    }

    /// Ends a running hunt and lets the mouse button go.
    fn stop_hunter(&mut self, now: Instant, reason: StopReason) {
        if !self.hunter.is_running() {
            return;
        }
        if let Err(error) = self.with_harpoon(|hunter, ports| hunter.stop(ports)) {
            log::warn!("Harpoon: the mouse release failed ({error}), trying once more");
            let _ = self.deps.input.mouse_left_up();
        }
        self.hunt_ended(now, reason.to_string());
    }

    fn hunt_ended(&mut self, now: Instant, reason: String) {
        log::info!("Harpoon hunt stopped: {reason}");
        self.harpoon_stop = Some(reason);
        let was_running = self.runtime.started.is_some();
        self.runtime.end(now);
        if was_running {
            self.send_summary(now);
        }
    }

    fn stop_macro(&mut self, now: Instant, reason: StopReason) {
        let events = self.with_io(|machine, io| machine.stop(now, reason, io));
        self.handle_events(now, events);
    }

    fn restart_cast_cycle(&mut self, now: Instant) {
        if self.testing.is_none() && self.is_running() && self.link.is_some() {
            let events = self.with_io(|machine, io| machine.restart_cast_cycle(now, io));
            self.handle_events(now, events);
        }
    }

    fn handle_events(&mut self, now: Instant, events: Vec<MacroEvent>) {
        for event in events {
            log::info!("{}", event_line(&event));
            match &event {
                MacroEvent::Resumed if self.note.as_deref() == Some(CLICK_INTO_ROBLOX_NOTE) => self.note = None,
                MacroEvent::ReelStarted => {
                    self.catches.reel_started(now);
                    self.reel_snaps.begin(now, &applog::local_timestamp());
                }
                MacroEvent::ReelEnded { success, .. } => {
                    if self.machine.is_taken_over() {
                        let outcome = if *success { "caught" } else { "lost" };
                        log::info!("Proactive: the reel ended ({outcome}), handing back");
                    }
                    self.reel_snaps.end();
                    self.save_trace(*success);
                    self.reel_ended(now, &event);
                }
                MacroEvent::Stopped(reason) => {
                    // A stop of the machine (a fault, a disconnect) ends the watch like it ends a run.
                    self.watching = false;
                    self.reel_snaps.end();
                    let was_running = self.runtime.started.is_some();
                    self.runtime.end(now);
                    self.feeding.schedule.forget_skips();
                    self.chores.withdraw_all();
                    if was_running {
                        self.send_summary(now);
                        let again = Resume::follows(reason).then(|| self.resume.plan(now));
                        if let Some(wait) = again {
                            log::info!("Macro: starting again in {} s", wait.as_secs());
                        }
                        if *reason != StopReason::User
                            && let Some(message) = discord::stopped_message(&reason.to_string(), again, &self.settings)
                        {
                            self.ping(message);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Writes the fish and bar trace of the reel that just ended to `reels/`.
    fn save_trace(&mut self, caught: bool) {
        let rows = self.machine.take_trace();
        let Some(dir) = &self.deps.catches_dir else { return };
        if rows.is_empty() {
            return;
        }
        let stamp = applog::local_timestamp();
        if let Err(error) = reeltrace::write(dir, &stamp, caught, &rows) {
            log::info!("Could not write the reel trace: {error}");
        }
        // Reels that broke the Perfect Catch or missed a Noiseform strike are also kept for good in reels/misses.
        let missed = crate::reel::adaptive::MISSED_STRIKES.load(std::sync::atomic::Ordering::Relaxed);
        let strikes = missed.saturating_sub(std::mem::replace(&mut self.missed_strikes, missed));
        let broken = reeltrace::perfect_broken(&rows);
        if strikes > 0 || broken {
            let what = match (broken, strikes > 0) {
                (true, true) => "perfect-and-strike",
                (true, false) => "perfect",
                _ => "strike",
            };
            match reeltrace::write_miss(dir, &stamp, what, &rows) {
                Ok(path) => log::info!("Reel kept in misses ({what}): {}", path.display()),
                Err(error) => log::info!("Could not write the missed reel: {error}"),
            }
        }
    }

    fn reel_ended(&mut self, now: Instant, event: &MacroEvent) {
        self.feeding.catch_ready = true;
        if matches!(event, MacroEvent::ReelEnded { success: true, .. }) {
            self.alive = Some((now, false));
        }
        let context = RowContext { config: config_label(self.settings.active), rod: self.rod.current(), traits: self.catches.watch.traits_text() };
        if let Some(record) = catch_row(event, context) {
            self.catches.queue(now, record);
        }
    }

    /// Tells Discord once when a fishing run has caught nothing for `STALLED_AFTER`.
    fn watch_for_stall(&mut self, now: Instant) {
        // Proactive waits for the player's own casts, and a hunt has no catches.
        if !self.is_running() || self.watching || self.hunter.is_running() || self.testing.is_some() {
            self.alive = None;
            return;
        }
        let (since, told) = *self.alive.get_or_insert((now, false));
        if told || now.saturating_duration_since(since) < STALLED_AFTER {
            return;
        }
        self.alive = Some((since, true));
        let minutes = STALLED_AFTER.as_secs() / 60;
        log::warn!("Macro: nothing caught for {minutes} minutes");
        if let Some(message) = discord::stalled_message(minutes, self.machine.status().paused, &self.settings) {
            self.ping(message);
        }
    }

    /// Starts the run again once its wait after a fault is over and the game can be read.
    fn resume_if_due(&mut self, now: Instant) {
        if self.resume.at.is_none_or(|at| now < at) {
            return;
        }
        let too_late = self.resume.stopped.is_none_or(|stopped| now.saturating_duration_since(stopped) >= RESUME_WINDOW);
        if too_late || self.is_running() || self.appraise_mode() {
            self.resume.at = None;
        } else if self.attach == AttachStatus::Attached {
            self.resume.at = None;
            log::info!("Macro: starting again after the fault");
            self.start(now);
        }
    }

    fn handle(&mut self, now: Instant, command: Command) -> ControlFlow<()> {
        if matches!(command, Command::Toggle | Command::Start | Command::Stop) {
            // The player decides from here on.
            self.resume.at = None;
        }
        match command {
            Command::Toggle if self.is_running() => self.stop_by_user(now),
            // F1 (with this app's window in front as often as Roblox) and Start pressed in this app's window: Roblox
            // goes back to the front first when it is the window right behind.
            Command::Toggle | Command::Start => {
                let behind = !self.is_running() && !self.front_roblox();
                self.start_chosen(now);
                // The run waits for Roblox to come to the front; the note says how.
                if behind && self.is_running() {
                    self.note = Some(CLICK_INTO_ROBLOX_NOTE.into());
                }
            }
            Command::Stop => self.stop_by_user(now),
            Command::SetSettings(settings) => self.set_settings(now, *settings),
            Command::RetryOffsets => self.retry_offsets(now),
            Command::ExportWatched => self.export_watched(),
            Command::TestDiscord => self.test_discord(),
            Command::Enchant => self.toggle_enchant(now),
            Command::Test(run) => self.start_test(now, run),
            Command::Shutdown => return ControlFlow::Break(()),
        }
        ControlFlow::Continue(())
    }

    /// Appraise mode: F1 and Start run auto appraise instead of fishing or the harpoon.
    fn appraise_mode(&self) -> bool {
        self.settings.auto_appraise
    }

    /// Starts what F1 and Start start: auto appraise in Appraise mode, otherwise fishing or the harpoon.
    fn start_chosen(&mut self, now: Instant) {
        if self.appraise_mode() {
            self.start_appraise(now);
        } else {
            self.start(now);
        }
    }

    /// Brings Roblox to the front for a Start pressed in this app's window, but only when Roblox is the window
    /// right behind it; never past another app, and never by clicking into the game. False when Roblox is
    /// attached and still not in front afterwards.
    fn front_roblox(&mut self) -> bool {
        if self.attach != AttachStatus::Attached {
            return true;
        }
        let Some(link) = self.link.as_ref() else { return true };
        if link.window.is_foreground() {
            return true;
        }
        if !link.window.is_right_behind_front() {
            log::info!("Start: Roblox is not right behind this window, waiting for a click into Roblox");
            return false;
        }
        let fronted = link.window.bring_to_front();
        if fronted {
            log::info!("Start: brought Roblox to the front");
        } else {
            log::warn!("Start: Windows did not bring Roblox to the front");
        }
        fronted
    }

    fn start(&mut self, now: Instant) {
        if self.is_running() {
            return;
        }
        if self.attach != AttachStatus::Attached {
            self.note = Some("Join Fisch before starting".into());
            return;
        }
        if self.feeding.task.is_some() {
            self.note = Some("Wait for the aquarium window to close".into());
            return;
        }
        if self.rod_swap.task.is_some() || self.totems.task.is_some() || self.recharge.task.is_some() {
            self.note = Some("Wait for the chore under way to finish".into());
            return;
        }
        // A new Start gives every rod rule its chances again.
        self.rod_swap.blocked.clear();
        self.rod_swap.failures = None;
        if self.settings.mode == Mode::Proactive {
            self.start_watching(now);
            return;
        }
        if self.settings.mode == Mode::Harpoon {
            self.hunter = harpoon::Hunter::new(HarpoonSettings::from(&self.settings));
            self.hunter.start();
            self.harpoon_stop = None;
            self.note = None;
            self.runtime.begin(now);
            log::info!("Harpoon hunt started");
            return;
        }
        self.reel_in_use = self.settings.active_config().reel;
        self.machine.set_controller(Box::new(AdaptiveController::new(self.reel_in_use)));
        self.apply_rod_profile();
        let events = self.with_io(|machine, io| machine.start(now, io));
        self.handle_events(now, events);
        self.note = None;
        self.feeding.catch_ready = true;
        self.runtime.begin(now);
        log::info!("Macro started with the {} config", config_label(self.settings.active));
    }

    /// The mode the run under way was started in. Rod when nothing runs.
    fn running_mode(&self) -> Mode {
        if self.hunter.is_running() {
            Mode::Harpoon
        } else if self.watching {
            Mode::Proactive
        } else {
            Mode::Rod
        }
    }

    /// Proactive mode: starts watching for casts made by hand, with the reel settings and rod profile of a run.
    fn start_watching(&mut self, now: Instant) {
        self.reel_in_use = self.settings.active_config().reel;
        self.machine.set_controller(Box::new(AdaptiveController::new(self.reel_in_use)));
        self.apply_rod_profile();
        self.watching = true;
        self.armed = true;
        self.note = None;
        self.runtime.begin(now);
        log::info!("Proactive: watching for your casts with the {} config", config_label(self.settings.active));
    }

    /// Proactive mode: stops watching and hands back a cast it has taken over, with the mouse button up.
    fn stop_watching(&mut self, now: Instant, reason: StopReason) {
        if !self.watching {
            return;
        }
        self.watching = false;
        self.with_io(|machine, io| machine.hand_back(now, io));
        if self.pull_watch.is_running() && self.with_pull_watch(|hunter, ports| hunter.stop(ports)).is_err() {
            let _ = self.deps.input.mouse_left_up();
        }
        log::info!("Proactive: watching stopped ({reason})");
        let was_running = self.runtime.started.is_some();
        self.runtime.end(now);
        if was_running {
            self.send_summary(now);
        }
    }

    /// Proactive mode, every step while watching: plays out a cast taken over and hands it back after its reel,
    /// or looks for the shake or the reel of a cast made by hand.
    fn tick_watch(&mut self, now: Instant) {
        if self.machine.is_taken_over() {
            self.tick_macro(now);
            let phase = self.machine.status().phase;
            if self.machine.is_taken_over() && !matches!(phase, Phase::Shake | Phase::Fishing) {
                self.with_io(|machine, io| machine.hand_back(now, io));
                self.armed = false;
                log::info!("Proactive: handed back, waiting for your next cast");
            }
            return;
        }
        if self.tick_pull_watch(now) {
            return;
        }
        self.watch_for_cast(now);
    }

    /// Takes over a cast made by hand once its shake button or its reel shows, with Roblox in front. Never in
    /// Appraise mode.
    fn watch_for_cast(&mut self, now: Instant) {
        if self.appraise_mode() || self.attach != AttachStatus::Attached || self.machine.status().phase != Phase::Off {
            return;
        }
        let Some(link) = self.link.as_mut() else { return };
        if !link.window.is_foreground() || FishingGame::check_session(&mut link.memory).is_err() {
            return;
        }
        let reeling = FishingGame::reel(&mut link.memory).is_ok_and(|reel| reel.gui_visible && reel.bars.is_some());
        let shaking = !reeling && FishingGame::shake_button(&mut link.memory).is_ok_and(|button| button.is_some());
        if !reeling && !shaking {
            self.armed = true;
            return;
        }
        if !self.armed {
            return;
        }
        self.reel_in_use = self.settings.active_config().reel;
        self.machine.set_controller(Box::new(AdaptiveController::new(self.reel_in_use)));
        self.apply_rod_profile();
        log::info!("Proactive: took over the {}", if reeling { "reel" } else { "shake" });
        let events = self.with_io(|machine, io| machine.take_over(now, io));
        self.handle_events(now, events);
    }

    /// Ends an appraise run for `why` ("by you"), releases what it holds and says how far it got.
    fn stop_appraise(&mut self, now: Instant, why: &str) {
        if let Some(mut task) = self.appraising.take() {
            task.release(&mut *self.deps.input);
            let line = format!("Appraising stopped {why}: {} tries, {} C$", task.tries(), task.spent());
            log::info!("Auto appraise: {line}");
            self.appraise_status = Some(line.clone());
            self.note = Some(line);
            self.runtime.end(now);
        }
    }

    fn stop_by_user(&mut self, now: Instant) {
        if self.testing.take().is_some() {
            // The run under test sees the stop on its next step and cleans up.
            log::info!("Test: stopped by you");
            self.note = Some("Test stopped".into());
            self.cancel_rod_swap("stopped by you");
            return;
        }
        if self.appraising.is_some() {
            self.stop_appraise(now, "by you");
            return;
        }
        if let Some(mut task) = self.enchanting.take() {
            task.release(&mut *self.deps.input);
            log::info!("Auto enchant stopped by you after {} rolls", task.rolls());
            self.note = Some(format!("Enchanting stopped after {} rolls", task.rolls()));
            self.runtime.end(now);
            return;
        }
        self.cancel_feeding("stopped by the user");
        self.cancel_rod_swap("stopped by you");
        self.stop_watching(now, StopReason::User);
        self.stop_macro(now, StopReason::User);
        self.stop_hunter(now, StopReason::User);
    }

    fn set_settings(&mut self, now: Instant, settings: Settings) {
        if self.appraising.is_some() && !settings.auto_appraise {
            self.stop_appraise(now, "because Appraise mode was turned off");
        }
        if settings.active != self.settings.active {
            log::info!("Config switched to {}", config_label(settings.active));
        }
        if self.is_running() && settings.active_config().reel != self.reel_in_use {
            self.note = Some("Reel settings apply from the next start".into());
        }
        if self.is_running() && settings.mode != self.running_mode() {
            self.note = Some("The mode applies from the next start".into());
            log::info!("Mode changed while running: it applies from the next start");
        }
        if settings.auto_totem != self.settings.auto_totem {
            self.totems.keepers.values_mut().for_each(Keeper::reset);
        }
        // A totem taken off the list is forgotten; one put back starts fresh.
        let listed: Vec<String> = settings.totems.iter().map(|rule| totem_key(&rule.name)).collect();
        self.totems.keepers.retain(|name, _| listed.contains(name));
        self.machine.set_config(settings.active_config().clone());
        self.url.offer(&settings.offsets_custom_url, now);
        if settings.offset_finder && !self.settings.offset_finder {
            // Just switched on: look at once instead of waiting for the next try.
            self.desk.probe = None;
            self.finder.next_try = None;
        }
        self.settings = settings;
    }

    fn retry_offsets(&mut self, now: Instant) {
        if self.desk.pending.is_some() {
            self.note = Some("Offsets are already being fetched".into());
            return;
        }
        if self.desk.last_retry_press.is_some_and(|last| now.saturating_duration_since(last) < MANUAL_RETRY_GAP) {
            self.note = Some("Wait a few seconds before asking for offsets again".into());
            return;
        }
        self.desk.last_retry_press = Some(now);
        self.desk.retry_asked = true;
        self.desk.probe = None;
        self.slow_due = now;
        log::info!("Offsets: asking again for the current build");
        self.note = self.link.is_some().then(|| "Offsets are asked again on the next attach".to_string());
    }

    /// Starts the export on a thread of its own. Walking the watched trees takes thousands of reads,
    /// which must never hold up a tick while the macro holds the mouse.
    fn export_watched(&mut self) {
        let Some(link) = self.link.as_ref() else {
            self.note = Some("Not attached: nothing to export".into());
            return;
        };
        let (pid, table) = (link.pid, link.memory.game().offsets.clone());
        thread::spawn(move || write_watched(pid, table));
    }

    fn slow_clock(&mut self, now: Instant) {
        for event in self.log.poll() {
            self.on_log_event(now, event);
        }
        if self.link.is_some() {
            self.check_link(now);
        } else {
            self.try_attach(now);
        }
        self.read_rod_and_extras(now);
        self.apply_rod_profile();
    }

    fn on_log_event(&mut self, now: Instant, event: LogEvent) {
        self.game_joined = matches!(event, LogEvent::JoinLoaded { .. });
        if matches!(event, LogEvent::Joining { .. } | LogEvent::JoinLoaded { .. } | LogEvent::Disconnected) {
            // Another server has another world: what was known of the last one says nothing about it.
            self.scout.reset(now);
        }
        match event {
            LogEvent::Disconnected => {
                if self.is_running() {
                    log::warn!("Roblox log: disconnected");
                    self.drop_enchant(now);
                    self.stop_macro(now, StopReason::Disconnected);
                    self.stop_hunter(now, StopReason::Disconnected);
                    self.stop_watching(now, StopReason::Disconnected);
                }
                log::info!("Roblox log: disconnect line");
            }
            LogEvent::Joining { place_id, .. } => log::info!("Roblox log: joining place {place_id}"),
            LogEvent::JoinLoaded { place_id, universe_id } => self.on_join_loaded(place_id, universe_id),
            LogEvent::ClientVersion { version_hash } => {
                log::info!("Roblox log: version {version_hash}");
                self.log_build = Some(version_hash.clone());
                self.slow_due = now;
            }
        }
    }

    fn on_join_loaded(&self, place_id: u64, universe_id: u64) {
        log::info!("Roblox log: joined place {place_id}");
        let universe = i64::try_from(universe_id).ok();
        if universe != Some(FISCH_UNIVERSE_ID) {
            log::info!("Roblox log: this universe is not Fisch");
        }
        let in_memory = self.link.as_ref().and_then(|link| link.memory.game().data_model_id("GameId"));
        if in_memory.is_some_and(|id| Some(id) != universe) {
            log::info!("Roblox log and game memory disagree on the universe");
        }
    }

    /// The user's offsets options. The rejected sources are added by the desk.
    fn source_options(&mut self, now: Instant) -> SourceOptions {
        SourceOptions { custom_url: self.url.usable(now), openmacro: self.settings.offsets_openmacro, rejected: Vec::new() }
    }

    fn try_attach(&mut self, now: Instant) {
        let Some((pid, _)) = process::find_roblox() else {
            self.attach = AttachStatus::WaitingForRoblox;
            self.game_joined = false;
            self.finder = FinderDesk::default();
            // The next Roblox may be another build: its log names it again.
            self.log_build = None;
            self.desk.forget_build(offsets::UNKNOWN_BUILD);
            return;
        };
        let Ok(process) = Process::attach(pid) else {
            self.attach = AttachStatus::WaitingForRoblox;
            return;
        };
        // A launcher may run Roblox from a folder with no build name: then the build the Roblox log named,
        // else only the public build's offsets are tried.
        let from_folder = process.image_path().ok().and_then(|path| process::version_hash(&path));
        let build = from_folder.or_else(|| self.log_build.clone()).unwrap_or_else(|| offsets::UNKNOWN_BUILD.to_string());
        if self.desk.probe_is_waiting(&build, now) {
            return;
        }
        let options = self.source_options(now);
        let Some(answer) = self.desk.offsets_for(now, Ask { build: &build, options, fetch: &self.deps.fetch }) else {
            let dont_fit = matches!(self.desk.status, OffsetsStatus::DontFit { .. });
            self.attach = if dont_fit { AttachStatus::OffsetsDontFit } else { AttachStatus::WaitingForOffsets };
            self.try_finder(now, process, &build);
            return;
        };
        let game = Game { process, offsets: answer.table.clone() };
        match game.probe() {
            Ok(()) => self.link_up(game, answer),
            Err(reason) => {
                self.probe_failed(now, &build, &reason);
                if offsets::feed_borrowed_from(&answer.feed).is_some() {
                    self.finder.layout = Some(answer);
                    self.try_finder(now, game.process, &build);
                }
            }
        }
    }

    /// Looks for this build's moving addresses in the game itself, when no site's offsets fit. What it finds
    /// is never saved: it is looked for at each attach.
    fn try_finder(&mut self, now: Instant, process: Process, build: &str) {
        if !self.settings.offset_finder || self.finder.next_try.is_some_and(|due| now < due) {
            return;
        }
        let Some(answer) = self.finder.layout_for(build, &self.desk.status, offsets::read_saved) else {
            return;
        };
        self.finder.next_try = Some(now + FINDER_GAP);
        let mut game = Game { process, offsets: answer.table.clone() };
        let started = Instant::now();
        let layout_from = offsets::feed_borrowed_from(&answer.feed).unwrap_or("unknown").to_string();
        match crate::finder::find(&mut game) {
            Ok(found) => {
                log::info!(
                    "Offset finder: found this build's offsets in {} ms (DataModel {:x}, engine {:x}, layout of {layout_from})",
                    started.elapsed().as_millis(),
                    found.data_model,
                    found.engine
                );
                let table = game.offsets.clone();
                self.link_up(game, Answer { table, origin: Origin::Found, saved: true, ..answer });
            }
            Err(reason) => log::warn!("Offset finder: nothing found for build {build} with the layout of {layout_from}: {reason}"),
        }
    }

    fn link_up(&mut self, game: Game, answer: Answer) {
        let Answer { build, feed, origin, saved, .. } = answer;
        let pid = game.process.pid;
        self.desk.probe = None;
        self.desk.status = OffsetsStatus::Ok { build: build.clone(), origin };
        self.attach = if Session::is_in_fisch(&game) { AttachStatus::Attached } else { AttachStatus::JoinFisch };
        let exe = if process::is_running(process::STORE_EXE, pid) { process::STORE_EXE } else { process::ROBLOX_EXE };
        let store = if exe == process::STORE_EXE { " (Microsoft Store)" } else { "" };
        log::info!("Attached to Roblox{store} pid {pid}, build {build}, offsets {}", origin.label());
        self.link = Some(Link {
            pid,
            exe,
            build,
            gui_checked: matches!(game.probe_gui(), Ok(true)),
            gui_failures: 0,
            unsaved_feed: (!saved).then_some(feed),
            memory: MemoryGame::new(game),
            window: Box::new(RobloxWindow::for_pid(pid)),
        });
    }

    fn probe_failed(&mut self, now: Instant, build: &str, reason: &str) {
        self.attach = self.desk.probe_failed(now, FailedProbe { build, reason, in_game: self.game_joined });
    }

    fn check_link(&mut self, now: Instant) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        if !process::is_running(link.exe, link.pid) {
            log::info!("Roblox process {} is gone", link.pid);
            self.game_joined = false;
            self.detach(now);
            return;
        }
        let in_fisch = Session::is_in_fisch(link.memory.game());
        self.attach = if in_fisch { AttachStatus::Attached } else { AttachStatus::JoinFisch };
        if !in_fisch {
            return;
        }
        if !link.gui_checked {
            self.check_gui(now);
        }
        self.save_feed();
    }

    /// Checks the GUI offsets once the player is in Fisch. Three failures in a row count as a failed probe.
    fn check_gui(&mut self, now: Instant) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let reason = match link.memory.game().probe_gui() {
            Ok(passed) => {
                link.gui_checked = passed;
                link.gui_failures = 0;
                return;
            }
            Err(reason) => reason,
        };
        link.gui_failures += 1;
        if link.gui_failures < GUI_CHECK_TRIES {
            log::info!("GUI check failed ({reason}), trying again");
            return;
        }
        let build = link.build.clone();
        self.detach(now);
        self.probe_failed(now, &build, &reason);
    }

    /// Saves a downloaded feed once, after the GUI check has passed in Fisch.
    fn save_feed(&mut self) {
        let Some(link) = self.link.as_mut().filter(|link| link.gui_checked) else {
            return;
        };
        let Some(feed) = link.unsaved_feed.take() else {
            return;
        };
        // Another build's offsets are not kept as this build's: the sites are asked again next time.
        if offsets::feed_borrowed_from(&feed).is_some() {
            return;
        }
        match offsets::save(&feed) {
            Ok(()) => {
                log::info!("Saved offsets for this build");
                self.desk.mark_saved();
            }
            Err(error) => log::info!("Could not save offsets: {error}"),
        }
    }

    fn detach(&mut self, now: Instant) {
        self.drop_enchant(now);
        self.stop_macro(now, StopReason::Disconnected);
        self.stop_hunter(now, StopReason::Disconnected);
        self.stop_watching(now, StopReason::Disconnected);
        self.cancel_rod_swap("Roblox went away");
        self.link = None;
        self.drop_feeding(now);
        self.machine.forget_ui_navigation();
        self.attach = AttachStatus::WaitingForRoblox;
        self.rod.reset();
        self.enchants.clear();
        self.rod_stats.clear();
        self.gear_read = None;
        self.extras = ReelExtras::default();
        self.beams = None;
        self.scout.reset(now);
    }

    /// Gives the reel the profile of the rod in hand (or none) and logs it when it changes.
    fn apply_rod_profile(&mut self) {
        let profiles = self.settings.rod_profiles.as_slice();
        let profile = self.rod.current().and_then(|rod| crate::settings::rod_profile_for(profiles, rod));
        let line = profile.map(|profile| format!("{} ({})", profile.rod, profile.describe()));
        let reel = profile.map(crate::settings::RodProfile::reel).unwrap_or_default();
        if line != self.rod_profile {
            match &line {
                Some(line) => log::info!("Rod profile: {line}"),
                None => log::info!("Rod profile: none for this rod"),
            }
            self.rod_profile = line;
        }
        self.machine.set_rod_profile(reel);
    }

    fn read_rod_and_extras(&mut self, now: Instant) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let populated = link.memory.is_hotbar_populated();
        if self.rod.should_read(now, populated) {
            let owned = link.memory.owned_rods();
            let held = link.memory.rod_name().and_then(|read| rod::owned_rod(&read, owned.as_deref()));
            // Holding another item: fall back to the rod the Equipment Bag marks as equipped.
            let read = held.or_else(|| if self.rod.current().is_none() { link.memory.equipped_rod_card() } else { None });
            if let Some(name) = self.rod.commit(read) {
                log::info!("Rod: {name}");
                self.gear_read = None;
            }
        }
        // Enchants and stats are read whenever Roblox is attached, fishing or not, every GEAR_READ_GAP.
        if let Some(rod) = self.rod.current().map(str::to_string)
            && self.gear_read.is_none_or(|last| now.saturating_duration_since(last) >= GEAR_READ_GAP)
        {
            self.gear_read = Some(now);
            link.memory.end_tick();
            self.enchants = link.memory.rod_enchants(&rod);
            self.rod_stats = link.memory.rod_stats(&rod);
        }
        self.machine.set_requiem(self.rod.current().is_some_and(rod::is_requiem));
        self.recharge.power = crate::recharge::RechargeGame::rod_power(&mut link.memory);
        // The rod swapper reads the cards only when it is on, only between catches, and at most every 30 s. The
        // cards are read even while the bag is put away: they keep their [Equipped] label.
        let phase = self.machine.status().phase;
        let between_catches = phase == Phase::Off || self.machine.at_cast_boundary();
        if self.settings.rod_swap
            && between_catches
            && self.rod_swap.task.is_none()
            && self.rod_swap.cards_read.is_none_or(|at| now.saturating_duration_since(at) >= ROD_CARDS_READ_GAP)
        {
            self.rod_swap.cards_read = Some(now);
            if let Some((owned, equipped)) = link.memory.rod_cards_light() {
                self.rod_swap.owned = owned;
                self.rod_swap.equipped = equipped;
            }
        }
        let reeling = self.machine.status().reel.is_some();
        self.extras = if reeling { link.memory.reel_extras() } else { ReelExtras::default() };
    }

    /// Asks for the aquarium's turn while a feeding is due, and starts the chore whose turn it is.
    /// A turn starts only between casts with the mouse up, so a run that is due mid-reel waits for the catch.
    fn start_feeding_if_due(&mut self, now: Instant) {
        // Appraise mode overrides everything: no chore starts while it is on.
        if self.appraise_mode() {
            return;
        }
        let at_boundary = self.machine.at_cast_boundary() && !self.machine.status().paused;
        let due = Gate {
            enabled: self.settings.auto_aquarium,
            catch_ready: self.feeding.catch_ready,
            due: self.feeding.schedule.is_due(now),
            at_boundary: true,
        };
        if due.open() {
            self.chores.request(Chore::Aquarium, aquarium::run_cap() + AQUARIUM_OVERHEAD);
        } else {
            self.chores.withdraw(Chore::Aquarium);
        }
        if self.totem_due(now) {
            self.chores.request(Chore::Totem, totem::RUN_CAP);
        } else {
            self.chores.withdraw(Chore::Totem);
        }
        if self.recharge_due(now) {
            self.chores.request(Chore::Recharge, recharge::RUN_CAP);
        } else {
            self.chores.withdraw(Chore::Recharge);
        }
        if self.rod_swap_due(now) {
            self.chores.request(Chore::RodSwitch, rodswap::RUN_CAP);
        } else {
            self.chores.withdraw(Chore::RodSwitch);
        }
        match self.chores.begin_next(now, at_boundary) {
            Some(Chore::RodSwitch) => self.begin_rod_swap(),
            Some(Chore::Aquarium) => self.begin_feeding(),
            Some(Chore::Totem) => self.begin_totem(),
            Some(Chore::Recharge) => self.begin_recharge(),
            // No other chore exists yet, so its turn ends at once.
            Some(other) => self.chores.finish(other),
            None => {}
        }
    }

    /// Whether the rod's Power is below the level the player keeps it at.
    fn recharge_due(&self, now: Instant) -> bool {
        let level = f32::from(self.settings.recharge_below);
        self.settings.auto_recharge
            && self.settings.mode == Mode::Rod
            && self.recharge.retry_at.is_none_or(|at| now >= at)
            && self.recharge.power.is_some_and(|power| power < level)
            // The altar only enchants at night.
            && self.scout.watch.state().is_some_and(|world| world.cycle.eq_ignore_ascii_case("Night"))
    }

    fn begin_recharge(&mut self) {
        let level = f32::from(self.settings.recharge_below);
        log::info!("Auto recharge: the Power is {:.0}%, refilling to {level:.0}%", self.recharge.power.unwrap_or_default());
        self.recharge.task = Some(recharge::Task::new(level));
    }

    /// Steps the recharge run, and ends it when the macro stopped or the run took too long.
    fn advance_recharge(&mut self, now: Instant) {
        let stuck = self.chores.overdue(now) == Some(Chore::Recharge);
        let running = self.is_running();
        let Some(task) = self.recharge.task.as_mut() else {
            return;
        };
        let failed = |reason: &str| recharge::Progress::Done(recharge::Outcome::Failed { reason: reason.into(), relics: task.relics() });
        let progress = match self.link.as_mut() {
            Some(_) if !running => failed("the macro stopped"),
            Some(_) if stuck => failed("the run took too long"),
            Some(link) => {
                let mut ports = recharge::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input, wheel: &mut *self.deps.wheel };
                task.update(now, &mut ports)
            }
            None => failed("Roblox is not attached"),
        };
        let recharge::Progress::Done(outcome) = progress else {
            return;
        };
        if let Some(mut task) = self.recharge.task.take() {
            task.release(&mut *self.deps.input);
        }
        self.chores.finish(Chore::Recharge);
        match outcome {
            recharge::Outcome::Full { power, relics } => {
                log::info!("Auto recharge: the Power is {power:.0}% after {relics} relics");
                self.recharge.power = Some(power);
                self.recharge.retry_at = None;
            }
            recharge::Outcome::OutOfRelics { power, relics } => {
                log::warn!("Auto recharge: no plain Enchant Relic shows in the inventory (Power {power:.0}% after {relics} relics), trying again in 10 min");
                self.note = Some("Recharge: no plain Enchant Relic shows in the inventory".into());
                self.recharge.power = Some(power);
                self.recharge.retry_at = Some(now + RECHARGE_EMPTY_RETRY);
            }
            recharge::Outcome::Failed { reason, relics } => {
                log::warn!("Auto recharge: {reason} after {relics} relics, trying again in 5 min");
                self.note = Some(format!("Recharge: {reason}"));
                self.recharge.retry_at = Some(now + RECHARGE_RETRY);
            }
        }
        self.restart_cast_cycle(now);
    }

    /// Whether the rod swapper's rules want a rod other than the equipped one. The equipped rod is the one whose
    /// Equipment Bag card says [Equipped], or else the rod the hotbar shows; with neither read nothing is swapped.
    /// Nothing is decided while the world is unread or was read for less than a minute, and a swapped rod is kept
    /// at least 3 minutes unless a rule higher in the list wants another.
    fn rod_swap_due(&mut self, now: Instant) -> bool {
        if !self.settings.rod_swap || self.settings.mode != Mode::Rod {
            self.rod_swap.wanted = None;
            return false;
        }
        if self.rod_swap.task.is_some() {
            return true;
        }
        // Rules that ask nothing of the world (any time, any weather, no event) need no world read and swap at once.
        let needs_world = self.settings.rod_rules.iter().any(|rule| !rodswap::holds(rule, None));
        let world = match self.scout.watch.state().cloned() {
            Some(world) => {
                let read_since = *self.rod_swap.world_since.get_or_insert(now);
                (now.saturating_duration_since(read_since) >= ROD_SWAP_WORLD_SETTLE).then_some(world)
            }
            None => {
                self.rod_swap.world_since = None;
                None
            }
        };
        if needs_world && world.is_none() {
            return false;
        }
        let pick = self.rod_swap.picker.wanted(&self.settings.rod_rules, world.as_ref(), now, &self.rod_swap.blocked);
        if pick != self.rod_swap.wanted {
            if let Some(pick) = &pick {
                log::info!("Rod swap: the rules want the {} (rule {})", pick.rod, pick.rule + 1);
            }
            self.rod_swap.wanted.clone_from(&pick);
        }
        let Some(pick) = pick else {
            return false;
        };
        let Some(equipped) = self.rod_swap.equipped.clone().or_else(|| self.rod.current().map(str::to_string)) else {
            return false;
        };
        if pick.rod.eq_ignore_ascii_case(equipped.trim()) {
            self.rod_swap.picker.confirm(&pick.rod, now);
            return false;
        }
        let dwelling = self.rod_swap.dwell.is_some_and(|(at, rule)| {
            let turn = self.settings.rod_rules.get(rule).map(|rule| rule.every_min).filter(|&minutes| minutes > 0);
            let kept = turn.map_or(ROD_SWAP_MIN_DWELL, |minutes| Duration::from_secs(minutes * 60).min(ROD_SWAP_MIN_DWELL));
            now.saturating_duration_since(at) < kept && pick.rule >= rule
        });
        !dwelling && self.rod_swap.retry_at.is_none_or(|at| now >= at)
    }

    fn begin_rod_swap(&mut self) {
        let Some(pick) = self.rod_swap.wanted.clone() else {
            self.chores.finish(Chore::RodSwitch);
            return;
        };
        let equipped = self.rod_swap.equipped.clone().or_else(|| self.rod.current().map(str::to_string));
        log::info!("Rod swap: equipping the {} (the {} is equipped)", pick.rod, equipped.as_deref().unwrap_or("unknown rod"));
        self.rod_swap.task = Some(rodswap::Task::new(&pick.rod, equipped.as_deref()));
    }

    /// Ends a swap under way with its clean-up (the button up, the rod's key with Roblox in front and the hand
    /// read without the rod), as when the macro stops, Roblox goes away or the app closes.
    fn cancel_rod_swap(&mut self, reason: &str) {
        let Some(mut task) = self.rod_swap.task.take() else {
            return;
        };
        match self.link.as_mut() {
            Some(link) => {
                let mut ports = rodswap::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input, wheel: &mut *self.deps.wheel };
                let _ = task.cancel(reason, &mut ports);
            }
            None => task.release(&mut *self.deps.input),
        }
        self.chores.finish(Chore::RodSwitch);
        log::info!("Rod swap: the swap to the {} was called off: {reason}", task.rod());
    }

    /// Steps the swap run, and ends it when the macro stopped or the run took too long.
    fn advance_rod_swap(&mut self, now: Instant) {
        if !self.is_running() {
            self.cancel_rod_swap("the macro stopped");
            return;
        }
        let stuck = self.chores.overdue(now) == Some(Chore::RodSwitch);
        let Some(task) = self.rod_swap.task.as_mut() else {
            return;
        };
        let progress = match self.link.as_mut() {
            Some(link) => {
                let mut ports = rodswap::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input, wheel: &mut *self.deps.wheel };
                if stuck { task.cancel("the swap took too long", &mut ports) } else { task.update(now, &mut ports) }
            }
            None => rodswap::Progress::Done(rodswap::Outcome::Failed { reason: "Roblox is not attached".into() }),
        };
        let rodswap::Progress::Done(outcome) = progress else {
            return;
        };
        let left_open = self.rod_swap.task.as_ref().is_some_and(rodswap::Task::left_open);
        if let Some(mut task) = self.rod_swap.task.take() {
            task.release(&mut *self.deps.input);
        }
        self.chores.finish(Chore::RodSwitch);
        self.on_rod_swap_outcome(now, outcome, left_open);
        self.restart_cast_cycle(now);
    }

    /// Takes in how a swap ended: the equipped rod, the turn and dwell clocks, and the failures in a row.
    fn on_rod_swap_outcome(&mut self, now: Instant, outcome: rodswap::Outcome, left_open: bool) {
        let rule = self.rod_swap.wanted.as_ref().map_or(usize::MAX, |pick| pick.rule);
        match outcome {
            rodswap::Outcome::Swapped { rod } | rodswap::Outcome::AlreadyEquipped { rod } => {
                log::info!("Rod swap: the {rod} is equipped");
                if left_open {
                    self.note = Some(format!("Rod swapped to the {rod}, but the Equipment Bag window stayed open"));
                }
                self.rod_swap.picker.confirm(&rod, now);
                self.rod_swap.dwell = Some((now, rule));
                // The next cast is the new rod's: its profile applies at once, not after the next hotbar read.
                if let Some(name) = self.rod.commit(Some(rod.clone())) {
                    log::info!("Rod: {name}");
                    self.gear_read = None;
                }
                self.rod_swap.equipped = Some(rod);
                self.rod_swap.retry_at = None;
                self.rod_swap.failures = None;
            }
            rodswap::Outcome::Failed { reason } => {
                let rod = self.rod_swap.wanted.as_ref().map(|pick| pick.rod.clone()).unwrap_or_default();
                // The player took the mouse or another window: that says nothing about the rod.
                let interrupted = reason.contains("not in front") || reason.contains("left the front") || reason.contains("mouse moved");
                let count = match &self.rod_swap.failures {
                    Some((last, count)) if interrupted && last.eq_ignore_ascii_case(&rod) => *count,
                    _ if interrupted => 0,
                    Some((last, count)) if last.eq_ignore_ascii_case(&rod) => count + 1,
                    _ => 1,
                };
                self.rod_swap.failures = Some((rod.clone(), count));
                self.rod_swap.retry_at = Some(now + ROD_SWAP_RETRY);
                if count >= ROD_SWAP_MAX_FAILURES {
                    log::warn!("Rod swap: {reason}; the swap to the {rod} failed {count} times in a row, its rules are off until the next Start");
                    self.note = Some(format!("Rod swap: the {rod} failed {count} times in a row ({reason}), its rules are off until the next Start"));
                    self.rod_swap.blocked.push(rod);
                    self.rod_swap.failures = None;
                    self.rod_swap.retry_at = None;
                } else {
                    log::warn!("Rod swap: {reason}, trying again in 5 min");
                    self.note = Some(format!("Rod swap: {reason}"));
                }
            }
        }
    }

    /// Whether a totem of the list is due. The highest one that is due and allowed becomes the next to use.
    fn totem_due(&mut self, now: Instant) -> bool {
        if self.totems.task.is_some() {
            return true;
        }
        if !self.settings.auto_totem || self.settings.mode == Mode::Harpoon {
            return false;
        }
        let fallback = Duration::from_secs(self.settings.totem_every_min * 60);
        let world = self.scout.watch.state().cloned();
        let mut next = None;
        for rule in self.settings.totems.iter().filter(|rule| !rule.name.trim().is_empty()) {
            let keeper = self.totems.keepers.entry(totem_key(&rule.name)).or_default();
            keeper.name(&rule.name);
            // Every totem is asked, so each keeps learning its effect, even when a higher one goes first.
            let due = if rule.every_min > 0 {
                !keeper.hunt_blocks(world.as_ref()) && keeper.is_due_every(now, Duration::from_secs(rule.every_min * 60))
            } else {
                keeper.is_due(now, world.as_ref(), fallback)
            };
            if next.is_none() && due && totem::allows(rule, world.as_ref()) {
                next = Some(rule.name.trim().to_string());
            }
        }
        // While one totem's effect is still being learned, the next one waits, so their changes are not mixed up.
        if self.totems.keepers.values().any(Keeper::is_watching) {
            next = None;
        }
        let due = next.is_some();
        self.totems.current = next;
        due
    }

    /// Owner build: runs one chore now with the macro stopped, so it can be tried without fishing.
    fn start_test(&mut self, now: Instant, run: TestRun) {
        if self.is_running() || self.feeding.task.is_some() || self.chores.running().is_some() {
            self.note = Some("Stop the macro before testing".into());
            return;
        }
        if self.attach != AttachStatus::Attached || self.link.is_none() {
            self.note = Some("Join Fisch before testing".into());
            return;
        }
        if !self.front_roblox() {
            self.note = Some(CLICK_INTO_ROBLOX_NOTE.into());
            return;
        }
        let chore = match &run {
            TestRun::RodSwap(rod) => {
                let rod = rod.trim();
                if rod.is_empty() {
                    self.note = Some("Pick a rod to swap to".into());
                    return;
                }
                let equipped = self.rod.current().map(str::to_string);
                log::info!("Test: swapping to the {rod} (the {} is equipped)", equipped.as_deref().unwrap_or("unknown rod"));
                self.rod_swap.task = Some(rodswap::Task::new(rod, equipped.as_deref()));
                (Chore::RodSwitch, rodswap::RUN_CAP)
            }
            TestRun::Recharge => {
                let Some(power) = self.recharge.power else {
                    self.note = Some("The rod's Power cannot be read".into());
                    return;
                };
                // One relic's worth above the Power now.
                let level = (power + 5.0).min(100.0);
                log::info!("Test: recharging from {power:.0}% to {level:.0}%");
                self.recharge.task = Some(recharge::Task::new(level));
                (Chore::Recharge, recharge::RUN_CAP)
            }
            TestRun::Totem => {
                let Some(name) = self.settings.totems.iter().map(|rule| rule.name.trim()).find(|name| !name.is_empty()).map(str::to_string) else {
                    self.note = Some("Add a totem rule first".into());
                    return;
                };
                log::info!("Test: using the {name}");
                self.totems.before = self.scout.watch.state().cloned();
                self.totems.task = Some(totem::Task::new(&name));
                self.totems.current = Some(name);
                (Chore::Totem, totem::RUN_CAP)
            }
        };
        if !self.chores.begin_now(chore.0, now, chore.1) {
            self.rod_swap.task = None;
            self.recharge.task = None;
            self.totems.task = None;
            self.note = Some("Another chore is running".into());
            return;
        }
        self.note = Some("Testing\u{2026} F1 stops it".into());
        self.testing = Some(run);
    }

    fn end_test(&mut self) {
        if let Some(run) = self.testing.take() {
            log::info!("Test: {run:?} ended");
            if self.note.as_deref().is_some_and(|note| note.starts_with("Testing")) {
                self.note = Some("Test done: see the Log tab".into());
            }
        }
    }

    /// Starts auto enchant when nothing else runs, or stops it while it rolls.
    fn toggle_enchant(&mut self, now: Instant) {
        if self.enchanting.is_some() {
            self.stop_by_user(now);
            return;
        }
        if self.is_running() || self.feeding.task.is_some() || self.totems.task.is_some() {
            self.note = Some("Stop the macro before enchanting".into());
            return;
        }
        if self.attach != AttachStatus::Attached {
            self.note = Some("Join Fisch before enchanting".into());
            return;
        }
        let goal = enchant::Goal { targets: enchant::parse_targets(&self.settings.enchant_targets), max_rolls: self.settings.enchant_max_rolls };
        if goal.targets.is_empty() {
            // Rolling with nothing to stop at would only spend relics.
            self.note = Some("Type the enchant you want in Settings > Enchant first".into());
            return;
        }
        // The button is in this app's window, so that one is in front.
        if !self.front_roblox() {
            self.note = Some(CLICK_INTO_ROBLOX_NOTE.into());
            return;
        }
        log::info!("Auto enchant started: stop at {:?}, at most {} rolls", goal.targets, goal.max_rolls);
        self.enchanting = Some(enchant::Task::new(goal));
        self.note = None;
        self.runtime.begin(now);
    }

    /// Starts auto appraise when nothing else runs. Owner build only; a refusal leaves a note.
    fn start_appraise(&mut self, now: Instant) {
        if self.appraising.is_some() {
            return;
        }
        if self.is_running() || self.feeding.task.is_some() || self.totems.task.is_some() || self.recharge.task.is_some() || self.rod_swap.task.is_some() {
            self.note = Some("Stop the macro before appraising".into());
            return;
        }
        if self.attach != AttachStatus::Attached {
            self.note = Some("Join Fisch before appraising".into());
            return;
        }
        if !self.settings.auto_appraise {
            self.note = Some("Turn Appraise mode on in the Appraise tab first".into());
            return;
        }
        let goal = appraise::Goal::from_settings(&self.settings);
        if goal.is_empty() {
            // Appraising with nothing to stop at would only spend C$.
            self.note = Some("Pick a mutation or a rule to stop at in the Appraise tab first".into());
            return;
        }
        log::info!(
            "Auto appraise started: stop at {:?}, shiny {}, sparkling {}, weight {} kg, at most {} C$ and {} tries",
            goal.mutations,
            goal.stop_shiny,
            goal.stop_sparkling,
            goal.min_weight_kg,
            goal.cap,
            goal.max_tries
        );
        self.appraising = Some(appraise::Task::new(goal));
        // Or the window says "Stopped by you" about an earlier run when the appraising ends by itself.
        self.machine.forget_stop_reason();
        self.harpoon_stop = None;
        self.appraise_status = None;
        self.note = None;
        self.runtime.begin(now);
    }

    /// Steps the appraise run and reports how it ended.
    fn advance_appraise(&mut self, now: Instant) {
        let Some(task) = self.appraising.as_mut() else {
            return;
        };
        let progress = match self.link.as_mut() {
            Some(link) => {
                let mut ports = appraise::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input };
                task.update(now, &mut ports)
            }
            None => appraise::Progress::Done(appraise::Outcome::Failed { reason: "Roblox is not attached".into(), tries: task.tries(), spent: task.spent() }),
        };
        let appraise::Progress::Done(outcome) = progress else {
            return;
        };
        if let Some(mut task) = self.appraising.take() {
            task.release(&mut *self.deps.input);
        }
        self.runtime.end(now);
        let note = appraise::outcome_note(&outcome);
        // The same ending again within a short while (a run that fails at once, over and over) is logged once.
        let repeat = self.appraise_logged.as_ref().is_some_and(|(last, at)| *last == note && now.saturating_duration_since(*at) < APPRAISE_LOG_QUIET);
        if repeat {
            log::debug!("Auto appraise: {note}");
        } else {
            log::info!("Auto appraise: {note}");
            self.appraise_logged = Some((note.clone(), now));
        }
        self.appraise_status = Some(note.clone());
        self.note = Some(note);
    }

    /// Steps the enchant run and reports how it ended.
    fn advance_enchant(&mut self, now: Instant) {
        let Some(task) = self.enchanting.as_mut() else {
            return;
        };
        let progress = match self.link.as_mut() {
            Some(link) => {
                let mut ports = enchant::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input };
                task.update(now, &mut ports)
            }
            None => enchant::Progress::Done(enchant::Outcome::Failed { reason: "Roblox is not attached".into(), rolls: task.rolls() }),
        };
        let enchant::Progress::Done(outcome) = progress else {
            return;
        };
        if let Some(mut task) = self.enchanting.take() {
            task.release(&mut *self.deps.input);
        }
        self.runtime.end(now);
        let note = match outcome {
            enchant::Outcome::Hit { rod, rolls: 0 } => format!("The rod already has a wanted enchant: {rod}"),
            enchant::Outcome::Hit { rod, rolls } => format!("Got it in {rolls} rolls: {rod}"),
            enchant::Outcome::OutOfRelics { rod, rolls } => format!("Out of relics after {rolls} rolls: {rod}"),
            enchant::Outcome::MaxRolls { rod, rolls } => format!("Stopped after {rolls} rolls: {rod}"),
            enchant::Outcome::Failed { reason, rolls } => format!("Enchanting stopped after {rolls} rolls: {reason}"),
        };
        log::info!("Auto enchant: {note}");
        self.note = Some(note);
    }

    fn begin_totem(&mut self) {
        let Some(name) = self.totems.current.clone() else {
            self.chores.finish(Chore::Totem);
            return;
        };
        log::info!("Auto totem: using the {name}");
        self.totems.before = self.scout.watch.state().cloned();
        self.totems.task = Some(totem::Task::new(&name));
    }

    /// Steps the totem run, and ends it when the macro stopped or the run took too long.
    fn advance_totem(&mut self, now: Instant) {
        let stuck = self.chores.overdue(now) == Some(Chore::Totem);
        let running = self.is_running();
        let Some(task) = self.totems.task.as_mut() else {
            return;
        };
        let progress = match self.link.as_mut() {
            Some(_) if !running => totem::Progress::Failed("the macro stopped".into()),
            Some(_) if stuck => totem::Progress::Failed("the run took too long".into()),
            Some(link) => {
                let mut ports = totem::Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input };
                task.update(now, &mut ports)
            }
            None => totem::Progress::Failed("Roblox is not attached".into()),
        };
        if progress == totem::Progress::Running {
            return;
        }
        let progress = match self.totems.task.take() {
            Some(mut task) => {
                task.release(&mut *self.deps.input);
                task.settle(progress)
            }
            None => progress,
        };
        self.chores.finish(Chore::Totem);
        let before = self.totems.before.take();
        let name = self.totems.current.take().unwrap_or_default();
        // A totem used every few minutes has no effect to learn, so nothing is watched after it.
        let timed = self.settings.totems.iter().any(|rule| totem_key(&rule.name) == totem_key(&name) && rule.every_min > 0);
        let before = if timed { None } else { before };
        let keeper = self.totems.keepers.entry(totem_key(&name)).or_default();
        match progress {
            totem::Progress::Used => {
                log::info!("Auto totem: used the {name}");
                keeper.used(now, before.as_ref());
            }
            totem::Progress::Failed(reason) => {
                log::warn!("Auto totem: {reason}, trying again in 2 min");
                self.note = Some(format!("Totem: {reason}"));
                keeper.failed(now);
            }
            totem::Progress::Running => {}
        }
        self.restart_cast_cycle(now);
    }

    fn begin_feeding(&mut self) {
        self.feeding.catch_ready = false;
        let buy_food = self.settings.aquarium_buy_food;
        let plan = if buy_food { "using the owned food and buying one of each shop food" } else { "using the owned food" };
        log::info!("Auto aquarium: {plan}");
        self.feeding.task = Some(Task::new().buy_food(buy_food).with_dump(self.feeding.dump.wanted()));
    }

    /// Ends a feeding run that cannot go on: Roblox was detached, or the worker closes. The run may have left
    /// its window open, so the watch is set and the next start closes the window before it casts.
    fn drop_feeding(&mut self, now: Instant) {
        let Some(task) = self.feeding.task.take() else {
            return;
        };
        self.chores.finish(Chore::Aquarium);
        if task.window_may_be_open() {
            log::warn!("Auto aquarium: the run was cut short, its window may still be open");
            self.feeding.watch_until = Some(now + AQUARIUM_WATCH);
        }
    }

    /// The task stays in its place while it runs, so a panic inside it leaves it there for `after_panic` to see.
    fn advance_feeding(&mut self, now: Instant) {
        if self.chores.overdue(now) == Some(Chore::Aquarium) {
            log::warn!("Auto aquarium: the run took too long, closing its window");
            self.cancel_feeding("the run took too long");
        }
        let Some(task) = self.feeding.task.as_mut() else {
            return;
        };
        let progress = match self.link.as_mut() {
            Some(link) => {
                let mut ports = Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input, wheel: &mut *self.deps.wheel };
                task.update(now, &mut ports)
            }
            None => Progress::Skipped("Roblox is not attached".into()),
        };
        if progress == Progress::Running {
            return;
        }
        let Some(mut task) = self.feeding.task.take() else {
            return;
        };
        self.chores.finish(Chore::Aquarium);
        if task.window_may_be_open() {
            self.feeding.watch_until = Some(now + AQUARIUM_WATCH);
        }
        if let Some(text) = task.take_dump() {
            self.save_aquarium_dump(&text);
        }
        self.feeding_ended(now, progress, Fed { feed_run: !task.closes_only() });
    }

    /// Writes the open window to the dump file, the first time in this app run only.
    fn save_aquarium_dump(&mut self, text: &str) {
        match self.feeding.dump.write(text) {
            Some(Ok(path)) => log::info!("Auto aquarium: wrote the open window to {}", path.display()),
            Some(Err(error)) => log::warn!("Auto aquarium: the window dump could not be written: {error}"),
            None => {}
        }
    }

    /// A finished feeding makes the next one due one hour later.
    fn mark_fed(&mut self, now: Instant) {
        log::info!("Auto aquarium: fed and closed the window");
        self.feeding.schedule.mark_ran(now);
        if !cfg!(test)
            && let Err(error) = crate::aquarium::schedule::save_last_fed(&crate::settings::default_dir(), std::time::SystemTime::now())
        {
            log::warn!("Auto aquarium: the time of the feed could not be saved: {error}");
        }
    }

    /// A skipped feeding is tried again after a gap, and after a few in a row not before the next start.
    fn mark_skipped(&mut self, now: Instant, reason: &str) {
        if self.feeding.schedule.mark_skipped(now) {
            log::warn!("Auto aquarium: {MAX_SKIPS} runs in a row were skipped, no more tries until the next Start (last: {reason})");
            self.note = Some(format!("Aquarium off until the next Start: {reason}"));
        } else {
            log::info!("Auto aquarium: the next try is in {} min", RETRY_GAP.as_secs() / 60);
        }
    }

    fn feeding_ended(&mut self, now: Instant, progress: Progress, fed: Fed) {
        match progress {
            Progress::Running => {}
            Progress::Finished if self.is_running() => {
                self.mark_fed(now);
                self.restart_cast_cycle(now);
            }
            Progress::Finished => log::info!("Auto aquarium: fed and closed the window after the stop, the next start feeds again"),
            Progress::Closed => {
                log::info!("Auto aquarium: closed the window that was left open");
                self.note = None;
                self.restart_cast_cycle(now);
            }
            Progress::Skipped(reason) => {
                log::warn!("Auto aquarium skipped: {reason}");
                self.note = Some(format!("Aquarium skipped: {reason}"));
                if self.is_running() && fed.feed_run {
                    self.mark_skipped(now, &reason);
                }
                self.restart_cast_cycle(now);
            }
            Progress::Stopped(reason) => {
                // Fishing goes on: a stopped macro sits idle until Roblox kicks it. The window, if it is
                // still open, is closed again before the next cast.
                log::warn!("Auto aquarium: {reason}, fishing goes on");
                self.note = Some(format!("Aquarium: {reason}"));
                if self.is_running() && fed.feed_run {
                    self.mark_skipped(now, &reason);
                }
                self.restart_cast_cycle(now);
            }
        }
    }

    /// Whether the macro may cast: false while a feeding run's window is still open.
    fn aquarium_window_clear(&mut self, now: Instant) -> bool {
        let (Some(until), Some(link)) = (self.feeding.watch_until, self.link.as_mut()) else {
            return true;
        };
        if !link.memory.window_open() {
            if now >= until {
                self.feeding.watch_until = None;
            }
            return true;
        }
        if link.window.is_foreground() {
            log::info!("Auto aquarium: the window is open, closing it before fishing");
            self.restart_cast_cycle(now);
            self.feeding.task = Some(Task::closer());
        } else {
            self.note = Some("Waiting for Roblox to close the aquarium window".into());
        }
        false
    }

    /// Tells a feeding run to end for `reason`. The task is kept, so the following steps close the window.
    fn cancel_feeding(&mut self, reason: &str) {
        let Some(mut task) = self.feeding.task.take() else {
            return;
        };
        let Some(link) = self.link.as_mut() else {
            log::warn!("Auto aquarium: Roblox is not attached, the feeding run is dropped");
            self.chores.finish(Chore::Aquarium);
            return;
        };
        let mut ports = Ports { game: &mut link.memory, window: &*link.window, input: &mut *self.deps.input, wheel: &mut *self.deps.wheel };
        task.cancel(reason, &mut ports);
        self.feeding.task = Some(task);
    }

    /// Reads the announcements and the reel's traits, at most every `FISH_READ_GAP` and only in Fisch.
    fn watch_fish(&mut self, now: Instant) {
        if self.attach != AttachStatus::Attached || !self.catches.read_is_due(now) {
            return;
        }
        let reeling = self.machine.status().reel.is_some();
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let traits = reeling.then(|| link.memory.special_traits());
        let seen = Seen { traits, announcements: link.memory.catch_announcements() };
        self.fish_seen(now, seen);
    }

    fn fish_seen(&mut self, now: Instant, seen: Seen) {
        for row in self.catches.observe(now, seen) {
            self.write_row(row);
        }
    }

    fn write_row(&mut self, record: CatchRecord) {
        if let Some(dir) = &self.deps.catches_dir
            && let Err(error) = catchlog::append(dir, &record)
        {
            log::info!("Could not write catches.csv: {error}");
        }
        log::info!("Catch row written: {}", row_log_line(&record));
        self.stats.record(&record);
        if record.success {
            self.count_target(&record);
        }
        self.note_rarest(&record);
        if let Some(message) = discord::catch_message(&record, &self.settings) {
            self.ping(message);
        }
        self.recent.push(record);
    }

    /// Tells Discord when this catch of the target fish makes a goal full.
    fn count_target(&mut self, record: &CatchRecord) {
        let (target, goal) = (self.settings.target_fish.trim().to_string(), self.settings.target_goal);
        let name = record.fish.name.as_deref().unwrap_or_default().to_lowercase();
        if goal == 0 || target.is_empty() || !name.contains(&target.to_lowercase()) {
            return;
        }
        let count = self.stats.caught_of(&target);
        if count.is_multiple_of(goal) {
            log::info!("Target fish: {count} caught this session");
            self.ping(discord::target_message(&target, count));
        }
    }

    /// Remembers the catch when it is the rarest of the session so far.
    fn note_rarest(&mut self, record: &CatchRecord) {
        let Some(odds) = record.fish.chance.as_deref().filter(|_| record.success).and_then(discord::odds) else {
            return;
        };
        if self.rarest.as_ref().is_none_or(|rarest| odds > rarest.odds) {
            self.rarest = Some(Rarest { odds, label: discord::fish_label(&record.fish) });
        }
    }

    /// Hunt Detect: starts a world read on a thread of its own when one is due, and takes the answer of
    /// the one in flight. The worker's own part is a channel look, so a tick is never held up by it.
    /// It runs whenever Fisch is attached, whether the macro is on or off.
    fn watch_world(&mut self, now: Instant) {
        if self.attach != AttachStatus::Attached {
            return;
        }
        if let Some(reply) = self.scout.pending.take() {
            match reply.try_recv() {
                Ok(Some(read)) => self.world_seen(read),
                // A failed read is skipped: the next one is asked for when it is due.
                Ok(None) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => self.scout.pending = Some(reply),
            }
            return;
        }
        let Some(link) = self.link.as_ref().filter(|_| now >= self.scout.due) else {
            return;
        };
        self.scout.due = now + WORLD_READ_GAP;
        let (pid, table) = (link.pid, link.memory.game().offsets.clone());
        let read = Arc::clone(&self.deps.world);
        let (answer, reply) = mpsc::channel();
        thread::spawn(move || {
            let _ = answer.send(read(pid, &table));
        });
        self.scout.pending = Some(reply);
    }

    /// Takes one read of the world: logs what changed, pings what the settings ask for, and keeps the line for the GUI.
    fn world_seen(&mut self, read: WorldState) {
        for event in self.scout.watch.observe(read) {
            log::info!("{}", event.log_line());
            self.ping_world(&event);
        }
        let state = self.scout.watch.state();
        if state != self.scout.state.as_deref() {
            self.scout.state = state.cloned().map(Arc::new);
        }
        let line = self.scout.watch.state().map(WorldState::summary).filter(|line| !line.is_empty());
        if line.as_deref() != self.scout.line.as_deref() {
            self.scout.line = line.map(Arc::from);
        }
    }

    fn ping_world(&mut self, event: &WorldEvent) {
        if let Some(message) = discord::world_message(event, &self.settings) {
            self.ping(message);
        }
    }

    /// The session's figures, sent when the macro stops and the settings ask for it.
    fn send_summary(&mut self, now: Instant) {
        let runtime = self.runtime.total(now);
        let summary = Summary {
            runtime,
            caught: self.stats.caught(),
            lost: self.stats.lost(),
            per_hour: self.stats.fish_per_hour(runtime),
            rarest: self.rarest.as_ref().map(|rarest| rarest.label.clone()),
        };
        if let Some(message) = discord::summary_message(&summary, &self.settings) {
            self.ping(message);
        }
    }

    fn test_discord(&mut self) {
        let sent = self.ping(discord::test_message());
        self.note = Some(if sent { DISCORD_TEST_NOTE } else { NO_WEBHOOK_NOTE }.to_string());
    }

    /// The local player's name, when it can be read. It is only used to keep it out of messages.
    fn player_names(&self) -> Vec<String> {
        let name = self.link.as_ref().and_then(|link| {
            let game = link.memory.game();
            game.local_player().map(|player| game.name(player))
        });
        name.into_iter().filter(|name| !name.is_empty() && name != UNREADABLE_NAME).collect()
    }

    /// Hands a message to the Discord queue. False when no usable webhook address is set, which sends nothing.
    fn ping(&mut self, message: discord::Message) -> bool {
        let url = self.settings.discord_webhook.0.trim().to_string();
        if !discord::is_webhook_url(&url) {
            return false;
        }
        let message = message.without(&self.player_names());
        log::info!("Discord: queued \"{}\"", message.title);
        self.deps.discord.post(&url, discord::payload(&message, &self.settings.discord_ping_user_id));
        true
    }
}

/// The key a totem's keeper is kept under: its name, trimmed and in lower case.
fn totem_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakegame::Tree;
    use crate::fishing::ReelView;
    use crate::settings::ShakeMode;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};

    const BUILD: &str = "version-test0000000000";
    const OLD_CATCH: &str = "You just caught a Sea Bass at 1.2kg! (20%)";
    const NEW_CATCH: &str = "You just caught a Big Cinnamon Cod at 2.5kg! (3.61%)";

    /// What a test makes go wrong with a mouse-up.
    #[derive(Default)]
    struct Mood {
        refuse_up: Cell<bool>,
        /// The next mouse-up panics, once.
        panic_on_up: Cell<bool>,
    }

    /// Records what was sent, by name.
    struct Recorder(Rc<RefCell<Vec<&'static str>>>, Rc<Mood>);

    impl InputSink for Recorder {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            self.0.borrow_mut().push("down");
            Ok(())
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            assert!(!self.1.panic_on_up.take(), "the test asked for a panic");
            if self.1.refuse_up.get() {
                return Err(InputError::Refused(5));
            }
            self.0.borrow_mut().push("up");
            Ok(())
        }

        fn tap_key(&mut self, _key: Key) -> Result<(), InputError> {
            self.0.borrow_mut().push("key");
            Ok(())
        }

        fn move_cursor(&mut self, _to: ScreenPoint) -> Result<(), InputError> {
            self.0.borrow_mut().push("move");
            Ok(())
        }

        fn type_text(&mut self, _text: &str) -> Result<(), InputError> {
            self.0.borrow_mut().push("type");
            Ok(())
        }
    }

    /// A folder under the system temp folder that is removed again.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("fisch-macro-worker-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = std::env::temp_dir().join(name);
            fs::create_dir_all(&path).expect("a temp folder");
            Self(path)
        }

        fn last_catch_line(&self) -> String {
            let text = fs::read_to_string(self.0.join("catches.csv")).expect("catches.csv");
            text.lines().last().unwrap_or_default().to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Keeps what was handed to the Discord queue: the address and the JSON. Nothing is sent.
    struct Posted(Rc<RefCell<Vec<(String, Value)>>>);

    impl Outbox for Posted {
        fn post(&mut self, url: &str, body: Value) {
            self.0.borrow_mut().push((url.to_string(), body));
        }
    }

    struct Bench {
        worker: Worker,
        sent: Rc<RefCell<Vec<&'static str>>>,
        mood: Rc<Mood>,
        /// The Discord messages the worker queued.
        posted: Rc<RefCell<Vec<(String, Value)>>>,
        t0: Instant,
    }

    impl Bench {
        /// The titles of the queued Discord messages, in order.
        fn posted_titles(&self) -> Vec<String> {
            self.posted.borrow().iter().map(|(_, body)| body["embeds"][0]["title"].as_str().unwrap_or_default().to_string()).collect()
        }
    }

    /// A game window that is in front, unless a test says otherwise or asks it to panic.
    #[derive(Default)]
    struct Glass {
        behind: Cell<bool>,
        panics: Cell<bool>,
        /// How often the worker asked to bring the game to the front.
        fronted: Cell<u32>,
        /// The game's window is the first one right behind the front window.
        right_behind: Cell<bool>,
    }

    impl GameWindow for Rc<Glass> {
        fn client_rect(&self) -> Option<ClientRect> {
            Some(ClientRect { x: 0, y: 0, w: 1000, h: 500 })
        }

        fn is_foreground(&self) -> bool {
            assert!(!self.panics.get(), "the test asked for a panic");
            !self.behind.get()
        }

        fn bring_to_front(&self) -> bool {
            self.fronted.set(self.fronted.get() + 1);
            self.behind.set(false);
            true
        }

        fn is_right_behind_front(&self) -> bool {
            self.right_behind.get()
        }

        fn cursor(&self) -> Option<ScreenPoint> {
            Some(ScreenPoint { x: 500, y: 250 })
        }
    }

    /// Links the worker to a fake game, as if Roblox were attached and in Fisch. The slow clock is put off,
    /// because it would look for a real Roblox process.
    fn link_to(bench: &mut Bench, tree: &Tree) -> Rc<Glass> {
        let glass = Rc::new(Glass::default());
        bench.worker.link = Some(Link {
            pid: process::FAKE_PID,
            exe: process::ROBLOX_EXE,
            build: BUILD.to_string(),
            memory: MemoryGame::new(tree.bake().0),
            window: Box::new(Rc::clone(&glass)),
            gui_checked: true,
            gui_failures: 0,
            unsaved_feed: None,
        });
        bench.worker.attach = AttachStatus::Attached;
        bench.worker.slow_due = bench.t0 + secs(3600.0);
        glass
    }

    /// A Fisch game with the player's character in it, and the aquarium window when `window_open`.
    fn fisch_tree(window_open: bool) -> Tree {
        let mut tree = Tree::fisch();
        tree.add_character();
        if window_open {
            let hud = tree.add(tree.player_gui, "ScreenGui", "hud");
            tree.frames(hud, &["safezone", "PersonalAquarium"]);
        }
        tree
    }

    /// Runs the loop's work every 10 ms for `seconds` and returns the time it ended at.
    fn work_for(bench: &mut Bench, from: Instant, seconds: f64) -> Instant {
        let steps = (seconds * 100.0).round() as u32;
        for step in 1..=steps {
            bench.worker.work(from + Duration::from_millis(u64::from(step) * 10));
        }
        from + Duration::from_millis(u64::from(steps) * 10)
    }

    fn bench_with(catches_dir: Option<PathBuf>) -> Bench {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mood = Rc::new(Mood::default());
        let posted = Rc::new(RefCell::new(Vec::new()));
        let deps = Deps {
            input: Box::new(Recorder(Rc::clone(&sent), Rc::clone(&mood))),
            wheel: Box::new(DryWheel),
            catches_dir,
            roblox_logs: vec![PathBuf::from(".")],
            fetch: Arc::new(|_, _| Fetch::Unreachable("tests do not ask".into())),
            world: Arc::new(|_, _| None),
            discord: Box::new(Posted(Rc::clone(&posted))),
        };
        let outlets = Outlets { shared: Arc::default(), repaint: Box::new(|| {}) };
        let worker = Worker::new(Settings::default(), deps, outlets);
        Bench { worker, sent, mood, posted, t0: Instant::now() }
    }

    fn bench() -> Bench {
        bench_with(None)
    }

    fn secs(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    fn snapshot_in(phase: Phase) -> Snapshot {
        let mut snapshot = Snapshot { attach: AttachStatus::Attached, ..Snapshot::default() };
        snapshot.status.phase = phase;
        snapshot
    }

    fn reel_end(success: bool, shake: (ShakeMode, f64), seconds: f64) -> MacroEvent {
        let shake = ShakeTiming { mode: Some(shake.0), duration: secs(shake.1) };
        MacroEvent::ReelEnded { success, duration: secs(seconds), shake: Some(shake) }
    }

    fn shown(id: usize, text: &str) -> Announcement {
        Announcement { id, text: text.to_string() }
    }

    fn seen(traits: Option<&[&str]>, announcements: &[Announcement]) -> Seen {
        let traits = traits.map(|names| names.iter().map(|name| name.to_string()).collect());
        Seen { traits, announcements: announcements.to_vec() }
    }

    fn start_without_roblox(bench: &mut Bench) {
        let now = bench.t0;
        bench.worker.with_io(|machine, io| machine.start(now, io));
        assert!(bench.worker.is_running());
    }

    fn downloaded_answer(source: &str) -> Answer {
        let feed = json!({ "version": BUILD, "source": source, "offsets": {} });
        Answer { build: BUILD.to_string(), table: Offsets::new(), feed, origin: Origin::Api, saved: false }
    }

    #[test]
    fn the_finder_takes_its_layout_from_the_tried_offsets_or_from_the_saved_ones_once_no_site_has_any() {
        let saved = || Some(json!({ "version": "version-0a", "source": "x", "offsets": { "FakeDataModelPointer": 4096, "Name": 104 } }));
        let waiting = OffsetsStatus::WaitingForBuild { build: BUILD.into() };
        let mut finder = FinderDesk::default();
        let from_saved = finder.layout_for(BUILD, &waiting, saved).expect("the saved layout");
        assert_eq!((from_saved.build.as_str(), from_saved.table["Name"], from_saved.origin), (BUILD, 104, Origin::Found));
        assert_eq!(offsets::feed_borrowed_from(&from_saved.feed), Some("version-0a"), "so it is never saved as this build's");
        for status in [OffsetsStatus::Offline { build: BUILD.into() }, OffsetsStatus::WaitingForBuild { build: "version-0b".into() }] {
            assert!(finder.layout_for(BUILD, &status, saved).is_none(), "a site may still have it: {status:?}");
        }
        finder.layout = Some(downloaded_answer("tried"));
        let tried = finder.layout_for(BUILD, &OffsetsStatus::Unknown, || None).expect("the tried layout");
        assert_eq!(offsets::feed_source(&tried.feed), Some("tried"));
        assert!(finder.layout_for("version-0b", &OffsetsStatus::Unknown, || None).is_none(), "another build's try does not count");
    }

    #[test]
    #[ignore = "needs a running Roblox in Fisch: only reads it"]
    fn live_a_build_no_site_has_is_attached_by_the_finder() {
        let mut real = offsets::read_saved().expect("saved offsets");
        for key in ["FakeDataModelPointer", "VisualEnginePointer"] {
            real["offsets"][key] = json!(0x1000);
        }
        let mut bench = bench();
        bench.worker.settings.offset_finder = false;
        bench.worker.deps.fetch = Arc::new(move |build: &str, _: &SourceOptions| Fetch::Downloaded(offsets::borrowed(real.clone(), build, "version-0a")));
        let mut now = bench.t0;
        for _ in 0..20 {
            now += secs(1.0);
            bench.worker.try_attach(now);
            thread::sleep(secs(0.02));
        }
        assert!(bench.worker.link.is_none() && bench.worker.finder.layout.is_some(), "not run while it is off");
        let on = Settings { offset_finder: true, ..bench.worker.settings.clone() };
        bench.worker.set_settings(now, on);
        now += secs(1.0);
        bench.worker.try_attach(now);
        assert_eq!(bench.worker.attach, AttachStatus::Attached);
        assert!(matches!(bench.worker.desk.status, OffsetsStatus::Ok { origin: Origin::Found, .. }));
    }

    #[test]
    fn status_line_has_a_text_for_every_state() {
        let waiting = [
            (AttachStatus::WaitingForRoblox, "Waiting for Roblox"),
            (AttachStatus::WaitingForOffsets, "Waiting for offsets"),
            (AttachStatus::CheckingOffsets, "Checking offsets against Roblox"),
            (AttachStatus::OffsetsDontFit, "Offsets don't work with this Roblox build"),
            (AttachStatus::JoinFisch, "Join Fisch to start"),
        ];
        for (attach, text) in waiting {
            assert_eq!(status_line(&Snapshot { attach, ..Snapshot::default() }), text);
        }
        let running = [
            (Phase::Off, "Ready"),
            (Phase::Casting, "Casting"),
            (Phase::Casted, "Waiting for a bite"),
            (Phase::Shake, "Shaking"),
            (Phase::Fishing, "Reeling"),
            (Phase::Done, "Finishing the catch"),
        ];
        for (phase, text) in running {
            assert_eq!(status_line(&snapshot_in(phase)), text);
        }
        let mut paused = snapshot_in(Phase::Fishing);
        paused.status.paused = true;
        assert_eq!(status_line(&paused), "Paused: Roblox is not the active window");
        let mut stopped = snapshot_in(Phase::Off);
        stopped.status.stop_reason = Some("Stopped: bad read".into());
        assert_eq!(status_line(&stopped), "Stopped: bad read");
    }

    #[test]
    fn a_late_tick_is_not_followed_by_catch_up_ticks() {
        let previous = Instant::now();
        let interval = Duration::from_millis(10);
        let at = |ms: u64| previous + Duration::from_millis(ms);
        assert_eq!(next_deadline(previous, at(3), interval), at(10));
        assert_eq!(next_deadline(previous, at(12), interval), at(12));
        assert_eq!(next_deadline(previous, at(500), interval), at(500));
    }

    #[test]
    fn automatic_offsets_requests_are_a_minute_apart() {
        let asked = Instant::now();
        assert!(may_request(None, asked));
        assert!(!may_request(Some(asked), asked + secs(59.0)));
        assert!(may_request(Some(asked), asked + secs(60.0)));
    }

    #[test]
    fn a_disconnect_line_stops_a_running_macro_and_a_version_line_never_does() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.on_log_event(now, LogEvent::Disconnected);
        assert_eq!(bench.worker.machine.status().stop_reason, None);
        start_without_roblox(&mut bench);
        bench.worker.on_log_event(now, LogEvent::ClientVersion { version_hash: BUILD.into() });
        assert!(bench.worker.is_running());
        bench.worker.on_log_event(now, LogEvent::Disconnected);
        assert!(!bench.worker.is_running());
        assert_eq!(bench.worker.machine.status().stop_reason.as_deref(), Some("Disconnected from Roblox"));
    }

    #[test]
    fn a_reel_end_becomes_a_catch_row_and_no_other_event_does() {
        let context = || RowContext { config: "Precise", rod: Some("Noiseform"), traits: "Shiny".into() };
        let row = catch_row(&reel_end(true, (ShakeMode::Enter, 3.0), 9.0), context()).expect("a row");
        assert!(row.success);
        assert_eq!(row.fish.mutation.as_deref(), Some("Shiny"));
        assert_eq!(row.fish.name, None);
        assert_eq!((row.config.as_str(), row.rod.as_deref()), ("Precise", Some("Noiseform")));
        let shake = row.shake.as_ref().expect("a shake");
        assert_eq!((shake.mode.as_str(), shake.duration), ("Enter", secs(3.0)));
        assert!(catchlog::to_csv_line(&row).contains(",caught,Precise,Noiseform,Enter,"));
        assert!(catch_row(&MacroEvent::ReelStarted, context()).is_none());
    }

    #[test]
    fn a_lost_reel_is_written_when_its_wait_is_over() {
        let folder = TempDir::new();
        let mut bench = bench_with(Some(folder.0.clone()));
        let now = bench.t0;
        bench.worker.handle_events(now, vec![reel_end(false, (ShakeMode::Click, 1.5), 4.0)]);
        bench.worker.write_due_rows(now + secs(1.0));
        assert_eq!(bench.worker.stats.lost(), 0);
        assert!(bench.worker.recent.shared().is_empty());
        bench.worker.write_due_rows(now + secs(2.0));
        assert_eq!(bench.worker.stats.lost(), 1);
        assert_eq!(bench.worker.recent.shared().len(), 1);
        assert_eq!(bench.worker.stats.shake_average("Click"), Some(secs(1.5)));
        assert!(folder.last_catch_line().contains(",lost,"));
    }

    /// An old announcement is on screen, a reel starts 3 s later and ends as caught 9 s after that.
    /// Returns the time of the reel end.
    fn caught_after_an_old_announcement(bench: &mut Bench, traits: &[&[&str]]) -> Instant {
        let old = [shown(1, OLD_CATCH)];
        let t0 = bench.t0;
        bench.worker.fish_seen(t0, seen(None, &old));
        let started = t0 + secs(3.0);
        bench.worker.fish_seen(started - secs(0.5), seen(None, &old));
        bench.worker.handle_events(started, vec![MacroEvent::ReelStarted]);
        for half_second in 1..18 {
            let names = traits.get(half_second / 9).copied();
            bench.worker.fish_seen(started + secs(half_second as f64 / 2.0), seen(names, &old));
        }
        let ended = started + secs(9.0);
        bench.worker.handle_events(ended, vec![reel_end(true, (ShakeMode::Enter, 3.0), 9.0)]);
        bench.worker.fish_seen(ended + secs(0.1), seen(None, &old));
        assert!(bench.worker.recent.shared().is_empty());
        ended
    }

    #[test]
    fn a_new_announcement_completes_the_row_at_once() {
        let mut bench = bench();
        let ended = caught_after_an_old_announcement(&mut bench, &[&["Shiny"], &["Shiny", "Sparkling"]]);
        let on_screen = [shown(1, OLD_CATCH), shown(2, NEW_CATCH)];
        bench.worker.fish_seen(ended + secs(0.3), seen(None, &on_screen));
        let rows = bench.worker.recent.shared();
        let row = rows.first().expect("the row is written before the give-up time");
        assert_eq!(row.fish.name.as_deref(), Some("Big Cinnamon Cod"));
        assert_eq!(row.fish.weight.as_deref(), Some("2.5kg"));
        assert_eq!(row.fish.chance.as_deref(), Some("3.61%"));
        assert_eq!(row.fish.mutation.as_deref(), Some("Shiny Sparkling"));
        assert_eq!(bench.worker.stats.mutations().get("Sparkling"), Some(&1));
        assert!(catchlog::to_csv_line(row).contains(",Big Cinnamon Cod,Shiny Sparkling,2.5kg,3.61%,9.00,caught,"));
        assert_eq!(row_log_line(row), "caught Big Cinnamon Cod, 2.5kg (3.61%) [Shiny Sparkling]");
    }

    #[test]
    fn a_row_without_an_announcement_is_written_after_the_give_up_time() {
        let mut bench = bench();
        let ended = caught_after_an_old_announcement(&mut bench, &[]);
        bench.worker.write_due_rows(ended + secs(1.0));
        assert!(bench.worker.recent.shared().is_empty());
        bench.worker.write_due_rows(ended + secs(2.0));
        let rows = bench.worker.recent.shared();
        let row = rows.first().expect("the row is written at the give-up time");
        assert!(catchlog::to_csv_line(row).contains(",?,,?,?,9.00,caught,"));
        assert!(bench.worker.stats.mutations().is_empty());
        assert_eq!(row_log_line(row), "caught");
    }

    #[test]
    fn only_a_caught_row_takes_an_announcement() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.handle_events(now, vec![reel_end(false, (ShakeMode::Enter, 1.0), 5.0)]);
        bench.worker.handle_events(now + secs(0.5), vec![reel_end(true, (ShakeMode::Enter, 1.0), 0.2)]);
        let eel = [shown(7, "You just caught an Eel at 1,200kg!")];
        bench.worker.fish_seen(now + secs(0.6), seen(None, &eel));
        let rows = bench.worker.recent.shared();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].fish.name.as_deref(), Some("Eel"));
        assert_eq!(rows[0].fish.weight.as_deref(), Some("1200kg"));
        assert_eq!(rows[0].fish.chance.as_deref(), Some(""));
        assert_eq!(bench.worker.catches.waiting.len(), 1);
        assert!(!bench.worker.catches.waiting[0].record.success);
    }

    #[test]
    fn a_worker_without_roblox_refuses_to_start_and_takes_settings() {
        let mut bench = bench();
        let now = bench.t0;
        assert!(bench.worker.handle(now, Command::Toggle).is_continue());
        assert!(!bench.worker.is_running());
        assert_eq!(bench.worker.note.as_deref(), Some("Join Fisch before starting"));
        let precise = Settings { active: ConfigName::Precise, ..Settings::default() };
        assert!(bench.worker.handle(now, Command::SetSettings(Box::new(precise))).is_continue());
        assert_eq!(bench.worker.settings.active, ConfigName::Precise);
        assert!(bench.worker.handle(now, Command::Shutdown).is_break());
    }

    #[test]
    fn aquarium_settings_are_taken_without_a_note() {
        let mut bench = bench();
        let settings = Settings { auto_aquarium: true, aquarium_buy_food: true, ..Settings::default() };
        let _ = bench.worker.handle(bench.t0, Command::SetSettings(Box::new(settings)));
        assert!(bench.worker.settings.auto_aquarium);
        assert!(bench.worker.settings.aquarium_buy_food);
        assert_eq!(bench.worker.note, None);
    }

    #[test]
    fn probe_waits_grow_and_then_stay_at_thirty_seconds() {
        let waits: Vec<u64> = [1, 2, 3, 4, 40].iter().map(|&failed| probe_wait(failed).as_secs()).collect();
        assert_eq!(waits, [2, 5, 10, 30, 30]);
    }

    #[test]
    fn offsets_are_blamed_only_after_four_failed_probes_in_a_joined_game() {
        let mut bench = bench();
        let mut now = bench.t0;
        for _ in 0..10 {
            now += secs(31.0);
            bench.worker.probe_failed(now, BUILD, "DataModel not found");
            assert_eq!(bench.worker.attach, AttachStatus::CheckingOffsets);
            assert_eq!(bench.worker.desk.status, OffsetsStatus::Checking { build: BUILD.into() });
        }
        assert_eq!(bench.worker.desk.probe.as_ref().map(|probe| probe.next_try), Some(now + secs(30.0)));
        bench.worker.game_joined = true;
        bench.worker.desk.answer = Some(Answer { origin: Origin::Saved, ..downloaded_answer("x") });
        for _ in 0..3 {
            bench.worker.probe_failed(now, BUILD, "DataModel not found");
            assert_eq!(bench.worker.attach, AttachStatus::CheckingOffsets);
        }
        bench.worker.probe_failed(now, BUILD, "DataModel not found");
        assert_eq!(bench.worker.attach, AttachStatus::OffsetsDontFit);
        assert_eq!(bench.worker.desk.status, OffsetsStatus::DontFit { build: BUILD.into() });
    }

    #[test]
    fn a_failed_probe_of_another_build_starts_a_new_count() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.probe_failed(now, BUILD, "no");
        bench.worker.probe_failed(now, BUILD, "no");
        bench.worker.probe_failed(now, "version-other", "no");
        let probe = bench.worker.desk.probe.as_ref().expect("a probe retry");
        assert_eq!((probe.build.as_str(), probe.failed), ("version-other", 1));
        assert_eq!(probe.next_try, now + secs(2.0));
        assert!(bench.worker.desk.probe_is_waiting("version-other", now + secs(1.0)));
        assert!(!bench.worker.desk.probe_is_waiting(BUILD, now + secs(1.0)));
    }

    #[test]
    fn only_a_loaded_join_counts_as_a_joined_game() {
        let mut bench = bench();
        let now = bench.t0;
        let joined = LogEvent::JoinLoaded { place_id: 1, universe_id: 2 };
        let others = [
            LogEvent::Disconnected,
            LogEvent::ClientVersion { version_hash: BUILD.into() },
            LogEvent::Joining { job_id: "job".into(), place_id: 1, ip: "0.0.0.0".into() },
        ];
        for other in others {
            bench.worker.on_log_event(now, joined.clone());
            assert!(bench.worker.game_joined);
            bench.worker.on_log_event(now, other);
            assert!(!bench.worker.game_joined);
        }
    }

    #[test]
    fn retry_has_a_cooldown_and_waits_for_a_fetch_in_flight() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.retry_offsets(now);
        assert!(bench.worker.desk.retry_asked);
        bench.worker.desk.retry_asked = false;
        bench.worker.retry_offsets(now + secs(5.0));
        assert!(!bench.worker.desk.retry_asked);
        assert_eq!(bench.worker.note.as_deref(), Some("Wait a few seconds before asking for offsets again"));
        let (_answer, reply) = mpsc::channel();
        bench.worker.desk.pending = Some(Pending { build: BUILD.into(), reply });
        bench.worker.retry_offsets(now + secs(11.0));
        assert!(!bench.worker.desk.retry_asked);
        assert_eq!(bench.worker.note.as_deref(), Some("Offsets are already being fetched"));
        bench.worker.desk.pending = None;
        bench.worker.retry_offsets(now + secs(11.0));
        assert!(bench.worker.desk.retry_asked);
        assert_eq!(bench.worker.note, None);
    }

    #[test]
    fn a_feeding_that_finishes_after_a_stop_leaves_the_schedule_due() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.feeding_ended(now, Progress::Finished, Fed { feed_run: true });
        assert!(bench.worker.feeding.schedule.is_due(now));
    }

    #[test]
    fn an_aquarium_window_that_will_not_close_does_not_stop_the_macro() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let now = bench.t0;
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        let stuck = Progress::Stopped("the aquarium window would not close".into());
        bench.worker.feeding_ended(now, stuck, Fed { feed_run: true });
        assert!(bench.worker.is_running());
        assert!(!bench.worker.feeding.schedule.is_due(now), "the feed is tried again after the retry gap");
    }

    #[test]
    fn a_skipped_feeding_waits_the_retry_gap_and_three_in_a_row_end_the_tries_until_the_next_start() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let now = bench.t0;
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        let skipped = || Progress::Skipped("the Fish Food Use button was not found".into());
        let feed = Fed { feed_run: true };
        bench.worker.feeding_ended(now, skipped(), feed);
        assert!(!bench.worker.feeding.schedule.is_due(now + RETRY_GAP - secs(0.001)), "not after every catch");
        assert!(bench.worker.feeding.schedule.is_due(now + RETRY_GAP));
        for _ in 0..5 {
            bench.worker.feeding_ended(now, skipped(), Fed { feed_run: false });
        }
        assert!(!bench.worker.feeding.schedule.gave_up(), "a run that only closed a window is not counted");
        bench.worker.feeding_ended(now, skipped(), feed);
        assert!(!bench.worker.feeding.schedule.gave_up());
        bench.worker.feeding_ended(now, skipped(), feed);
        assert!(bench.worker.feeding.schedule.gave_up());
        assert!(!bench.worker.feeding.schedule.is_due(now + secs(36_000.0)));
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("until the next Start")));
        assert!(bench.worker.on_command(now, Command::Stop).is_continue());
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        assert!(bench.worker.feeding.schedule.is_due(now), "a new start tries again");
    }

    #[test]
    fn a_due_feeding_asks_for_no_turn_after_the_tries_ended() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let now = bench.t0;
        bench.worker.settings.auto_aquarium = true;
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        bench.worker.feeding.watch_until = None;
        let feed = Fed { feed_run: true };
        for _ in 0..MAX_SKIPS {
            bench.worker.feeding_ended(now, Progress::Skipped("no food".into()), feed);
        }
        bench.worker.feeding.catch_ready = true;
        bench.worker.start_feeding_if_due(now + secs(36_000.0));
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.chores.running(), None);
    }

    #[test]
    fn a_feeding_that_runs_too_long_is_cancelled_and_frees_the_turn_when_it_ends() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let now = bench.t0;
        bench.worker.chores.request(Chore::Aquarium, secs(1.0));
        assert_eq!(bench.worker.chores.begin_next(now, true), Some(Chore::Aquarium));
        bench.worker.feeding.task = Some(Task::new());
        bench.worker.advance_feeding(now + secs(1.0) + crate::chores::GRACE);
        assert!(bench.worker.feeding.task.is_none(), "the cancelled run ended: no window was open");
        assert_eq!(bench.worker.chores.running(), None);
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("took too long")));
    }

    #[test]
    fn the_tick_meter_reports_once_a_minute() {
        let start = Instant::now();
        let mut meter = TickMeter::default();
        let reports: Vec<(u64, Duration)> =
            (0..=6001).filter_map(|tick| meter.tick(start + Duration::from_millis(tick * 10)).map(|average| (tick, average))).collect();
        assert_eq!(reports, [(6000, Duration::from_millis(10))]);
    }

    fn start_harpoon(bench: &mut Bench) {
        bench.worker.settings.mode = Mode::Harpoon;
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::Start);
    }

    #[test]
    fn given_harpoon_mode_when_started_then_the_rod_is_never_cast() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        start_harpoon(&mut bench);
        assert!(bench.worker.is_running());
        assert!(bench.worker.hunter.is_running());
        let t0 = bench.t0;
        work_for(&mut bench, t0, 3.0);
        assert_eq!(bench.worker.machine.status().phase, Phase::Off);
        assert!(!bench.sent.borrow().contains(&"down"), "no press: {:?}", bench.sent.borrow());
        assert!(bench.worker.feeding.task.is_none());
    }

    #[test]
    fn given_a_hunt_without_a_harpoon_gun_when_it_gives_up_then_the_status_line_says_so() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        start_harpoon(&mut bench);
        let t0 = bench.t0;
        work_for(&mut bench, t0, 5.0);
        assert!(!bench.worker.is_running());
        bench.worker.publish(t0);
        let snapshot = bench.worker.outlets.shared.lock().unwrap().clone();
        assert_eq!(status_line(&snapshot), "No harpoon gun found");
    }

    #[test]
    fn given_a_harpoon_catch_when_it_is_handled_then_it_is_counted_and_a_lost_one_too() {
        let mut bench = bench();
        let t0 = bench.t0;
        let caught = harpoon::Event::Caught { fish: "Cod_1234".into(), duration: secs(4.0) };
        bench.worker.handle_harpoon_events(t0, vec![caught, harpoon::Event::Lost { fish: "Eel_9".into() }]);
        assert_eq!((bench.worker.stats.caught(), bench.worker.stats.lost()), (1, 1));
        let recent = bench.worker.recent.shared();
        assert!(recent.iter().any(|row| row.fish.name.as_deref() == Some("Cod") && row.success));
        assert!(recent.iter().all(|row| row.config == "Harpoon"));
        assert_eq!(harpoon_fish_name("Big_Fish_77"), "Big_Fish");
        assert_eq!(harpoon_fish_name("Cod"), "Cod");
        assert_eq!(harpoon_fish_name("Flamekissed Hawkfish_6100c"), "Flamekissed Hawkfish");
    }

    #[test]
    fn given_a_running_hunt_when_stop_is_asked_then_it_ends_and_the_button_is_released() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        start_harpoon(&mut bench);
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::Toggle);
        assert!(!bench.worker.is_running());
        assert!(!bench.worker.hunter.is_running());
        assert_eq!(bench.worker.harpoon_stop, Some(StopReason::User.to_string()));
    }

    #[test]
    fn given_a_mode_change_while_running_then_it_waits_for_the_next_start() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        start_harpoon(&mut bench);
        let t0 = bench.t0;
        let rod = Settings::default();
        let _ = bench.worker.on_command(t0, Command::SetSettings(Box::new(rod)));
        assert!(bench.worker.hunter.is_running());
        assert_eq!(bench.worker.note.as_deref(), Some("The mode applies from the next start"));
    }

    #[test]
    fn dropping_a_worker_that_never_started_sends_one_mouse_up() {
        let Bench { worker, sent, .. } = bench();
        drop(worker);
        assert_eq!(*sent.borrow(), ["up"]);
    }

    #[test]
    fn a_release_refused_on_stop_is_retried_until_windows_takes_it() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        let now = work_for(&mut bench, t0, 0.5);
        assert_eq!(bench.sent.borrow().last(), Some(&"down"));
        bench.mood.refuse_up.set(true);
        assert!(bench.worker.on_command(now, Command::Stop).is_continue());
        assert!(!bench.worker.is_running());
        assert!(bench.worker.machine.is_mouse_down());
        let now = work_for(&mut bench, now, 0.1);
        assert!(bench.worker.machine.is_mouse_down());
        assert_eq!(bench.worker.pace(&mut Pacer::default(), now), TICK);
        assert_eq!(bench.sent.borrow().last(), Some(&"down"));
        bench.mood.refuse_up.set(false);
        let now = work_for(&mut bench, now, 0.01);
        assert!(!bench.worker.machine.is_mouse_down());
        assert_eq!(bench.sent.borrow().last(), Some(&"up"));
        assert_eq!(bench.worker.pace(&mut Pacer::default(), now), NUKE_WATCH, "attached: the Nuke watch keeps a short period");
    }

    #[test]
    fn a_panic_in_a_feeding_run_stops_the_macro_and_sets_the_aquarium_watch() {
        let mut bench = bench();
        let glass = link_to(&mut bench, &fisch_tree(false));
        let now = bench.t0;
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        bench.worker.feeding.watch_until = None;
        bench.worker.feeding.task = Some(Task::new());
        glass.panics.set(true);
        bench.worker.step(now);
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.feeding.watch_until, Some(now + AQUARIUM_WATCH));
        assert!(!bench.worker.is_running());
        assert_eq!(bench.worker.machine.status().stop_reason.as_deref(), Some("Stopped: internal error"));
        assert_eq!(bench.worker.note.as_deref(), Some(PANIC_NOTE));
        assert_eq!(bench.sent.borrow().last(), Some(&"up"));
    }

    #[test]
    fn a_feeding_run_cut_short_by_a_detach_or_a_shutdown_sets_the_aquarium_watch() {
        let mut bench = bench();
        let now = bench.t0;
        link_to(&mut bench, &fisch_tree(true));
        bench.worker.feeding.watch_until = None;
        bench.worker.feeding.task = Some(Task::new());
        bench.worker.detach(now);
        assert!(bench.worker.link.is_none() && bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.feeding.watch_until, None, "a run that never touched the window leaves none open");
        link_to(&mut bench, &fisch_tree(true));
        bench.worker.feeding.task = Some(Task::closer());
        bench.worker.detach(now);
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.feeding.watch_until, Some(now + AQUARIUM_WATCH));
        bench.worker.detach(now + secs(1.0));
        assert_eq!(bench.worker.feeding.watch_until, Some(now + AQUARIUM_WATCH), "a detach keeps the watch");
        bench.worker.feeding.watch_until = None;
        bench.worker.feeding.task = Some(Task::closer());
        bench.worker.shut_down(now + secs(2.0));
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.feeding.watch_until, Some(now + secs(2.0) + AQUARIUM_WATCH));
    }

    #[test]
    fn an_open_aquarium_window_is_closed_before_the_first_cast() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(true));
        let late = bench.t0 + secs(120.0);
        assert!(bench.worker.on_command(late, Command::Start).is_continue());
        bench.worker.work(late + secs(0.01));
        assert!(bench.worker.feeding.task.is_some(), "a closing run takes over");
        assert!(!bench.sent.borrow().contains(&"down"));
        assert!(!bench.sent.borrow().contains(&"key"));
    }

    #[test]
    fn the_start_up_watch_ends_at_the_first_look_when_no_window_is_open() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let late = bench.t0 + secs(120.0);
        assert!(bench.worker.on_command(late, Command::Start).is_continue());
        bench.worker.work(late + secs(0.01));
        assert_eq!(bench.worker.feeding.watch_until, None);
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.sent.borrow().last(), Some(&"key"));
    }

    #[test]
    fn a_panic_in_a_command_or_in_the_shutdown_stops_the_macro_and_the_loop_goes_on() {
        let mut bench = bench();
        let now = bench.t0;
        start_without_roblox(&mut bench);
        bench.mood.panic_on_up.set(true);
        assert!(bench.worker.on_command(now, Command::Stop).is_continue());
        assert!(!bench.worker.is_running());
        assert_eq!(bench.worker.machine.status().stop_reason.as_deref(), Some("Stopped: internal error"));
        assert_eq!(bench.worker.note.as_deref(), Some(PANIC_NOTE));
        assert_eq!(*bench.sent.borrow(), ["up"]);
        start_without_roblox(&mut bench);
        bench.mood.panic_on_up.set(true);
        assert_eq!(bench.worker.guarded(now, |worker| worker.shut_down(now)), None);
        assert!(!bench.worker.is_running());
        assert_eq!(*bench.sent.borrow(), ["up", "up"]);
        assert!(bench.worker.on_command(now, Command::Shutdown).is_break());
    }

    #[test]
    fn a_feed_that_fails_in_game_gets_its_source_rejected_until_retry() {
        let mut bench = bench();
        let now = bench.t0;
        bench.worker.game_joined = true;
        bench.worker.desk.answer = Some(downloaded_answer("0x67"));
        for _ in 0..4 {
            bench.worker.probe_failed(now, BUILD, "DataModel class reads ''");
        }
        assert_eq!(bench.worker.desk.rejected, ["0x67"]);
        assert_eq!(bench.worker.desk.status, OffsetsStatus::Unknown);
        assert!(bench.worker.desk.skip_gap);
        assert!(bench.worker.desk.probe.is_none());
        let options = bench.worker.source_options(now);
        assert_eq!(bench.worker.desk.request_options(options).rejected, ["0x67"]);
        bench.worker.retry_offsets(now);
        assert!(bench.worker.desk.take_retry());
        assert!(bench.worker.desk.rejected.is_empty());
    }

    #[test]
    fn a_request_carries_the_rejected_sources_and_its_answer_is_settled() {
        let asked: Arc<Mutex<Vec<SourceOptions>>> = Arc::default();
        let record = Arc::clone(&asked);
        let fetch: Fetcher = Arc::new(move |_, options| {
            record.lock().expect("the list").push(options.clone());
            Fetch::NotPublished
        });
        let mut desk = OffsetsDesk::new();
        desk.rejected_build = BUILD.to_string();
        desk.rejected = vec!["0x67".to_string()];
        let now = Instant::now();
        let ask = || Ask { build: BUILD, options: SourceOptions { openmacro: true, ..SourceOptions::default() }, fetch: &fetch };
        assert!(desk.offsets_for(now, ask()).is_none());
        assert_eq!(desk.status, OffsetsStatus::Fetching { build: BUILD.into() });
        let deadline = Instant::now() + secs(5.0);
        while desk.pending.is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
            assert!(desk.offsets_for(now, ask()).is_none());
        }
        assert_eq!(desk.status, OffsetsStatus::WaitingForBuild { build: BUILD.into() });
        let asked = asked.lock().expect("the list");
        assert_eq!(asked.len(), 1);
        assert!(asked[0].openmacro);
        assert_eq!(asked[0].rejected, ["0x67"]);
    }

    #[test]
    fn a_typed_address_is_used_only_after_it_settles_and_only_when_it_is_a_web_address() {
        let start = Instant::now();
        let mut url = SettledUrl::new("", start);
        url.offer("https://exa", start + secs(1.0));
        url.offer("https://example.org/offsets.json", start + secs(2.0));
        assert_eq!(url.usable(start + secs(3.4)), "");
        assert_eq!(url.usable(start + secs(3.5)), "https://example.org/offsets.json");
        url.offer("file:///C:/offsets.json", start + secs(10.0));
        assert_eq!(url.usable(start + secs(11.0)), "https://example.org/offsets.json");
        assert_eq!(url.usable(start + secs(12.0)), "");
        assert_eq!(SettledUrl::new("http://localhost/x", start).usable(start), "http://localhost/x");
    }

    #[test]
    fn the_armed_sink_passes_typed_text_on() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut sink = ArmedSink { inner: Recorder(Rc::clone(&sent), Rc::default()), pressed: false };
        sink.type_text("enchant relic").expect("typed");
        assert_eq!(*sent.borrow(), ["type"]);
    }

    #[test]
    fn the_armed_sink_passes_a_mouse_up_only_after_a_press() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let mut sink = ArmedSink { inner: Recorder(Rc::clone(&sent), Rc::default()), pressed: false };
        sink.mouse_left_up().expect("a quiet mouse up");
        assert!(sent.borrow().is_empty());
        sink.mouse_left_down().expect("a press");
        sink.mouse_left_up().expect("a release");
        assert_eq!(*sent.borrow(), ["down", "up"]);
    }

    #[test]
    fn a_timed_run_line_shows_the_reel_when_there_is_one() {
        let mut snapshot = snapshot_in(Phase::Fishing);
        snapshot.rod = Some("Noiseform".into());
        assert_eq!(run_line(secs(2.0), &snapshot), "   2.0s | Reeling | Offsets not checked yet | rod: Noiseform");
        snapshot.rod = None;
        snapshot.status.reel = Some(ReelView { fish: 0.4, bar_center: 0.5, bar_width: 0.3, destination: 0.7 });
        let line = run_line(secs(12.34), &snapshot);
        assert_eq!(line, "  12.3s | Reeling | Offsets not checked yet | rod: no rod read | reel fish 0.400 bar 0.500 width 0.300 destination 0.700");
    }

    const WEBHOOK: &str = "https://discord.com/api/webhooks/123456789012345678/test-token";
    const DISCORD_USER: &str = "123456789012345678";

    fn world_with(event: &str, spawns: &[&str]) -> WorldState {
        WorldState {
            weather: "Rain".into(),
            cycle: "Night".into(),
            season: "Autumn".into(),
            event: event.into(),
            spawns: Some(spawns.iter().map(|name| name.to_string()).collect()),
            ..WorldState::default()
        }
    }

    /// A bench in Fisch with a webhook and a user to mention.
    fn bench_with_webhook() -> Bench {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        bench.worker.settings.discord_webhook.0 = WEBHOOK.into();
        bench.worker.settings.discord_ping_user_id = DISCORD_USER.into();
        bench
    }

    fn written_catch(chance: &str, mutation: &str) -> CatchRecord {
        let mut record = catch_row(&reel_end(true, (ShakeMode::Enter, 0.5), 8.0), RowContext { config: "Dynamic", rod: None, traits: mutation.into() }).expect("a row");
        record.fish.name = Some("Big Trout".into());
        record.fish.weight = Some("2.5kg".into());
        record.fish.chance = Some(chance.into());
        record
    }

    #[test]
    fn given_a_known_world_when_a_hunt_starts_then_it_is_pinged_with_a_mention_and_shown() {
        let mut bench = bench_with_webhook();
        bench.worker.world_seen(world_with("None", &[]));
        assert!(bench.posted.borrow().is_empty(), "a first read with no hunt pings nothing");
        bench.worker.world_seen(world_with("None", &["Megalodon"]));
        assert_eq!(bench.posted_titles(), ["Hunt started: Megalodon"]);
        let (url, body) = bench.posted.borrow()[0].clone();
        assert_eq!(url, WEBHOOK);
        assert_eq!(body["content"], format!("<@{DISCORD_USER}>"));
        bench.worker.publish(bench.t0);
        let shown = bench.worker.outlets.shared.lock().unwrap().world.clone();
        assert_eq!(shown.as_deref(), Some("Rain \u{b7} Night \u{b7} Autumn \u{b7} Megalodon"));
    }

    #[test]
    fn given_a_hunt_running_at_attach_when_the_world_is_first_read_then_it_is_pinged_as_running() {
        let mut bench = bench_with_webhook();
        bench.worker.world_seen(world_with("None", &["Orcas", "Whales"]));
        assert_eq!(bench.posted_titles(), ["Hunt running: Orcas", "Hunt running: Whales"]);
    }

    #[test]
    fn given_the_default_toggles_when_the_server_event_changes_then_it_is_only_pinged_once_events_are_on() {
        let mut bench = bench_with_webhook();
        bench.worker.world_seen(world_with("None", &[]));
        bench.worker.world_seen(world_with("Shiny Surge", &[]));
        assert!(bench.posted.borrow().is_empty(), "event pings are off by default");
        bench.worker.settings.ping_events = true;
        bench.worker.world_seen(world_with("Mutation Surge", &[]));
        assert_eq!(bench.posted_titles(), ["Server event: Mutation Surge"]);
        assert!(bench.posted.borrow()[0].1.get("content").is_none(), "an event mentions nobody");
    }

    #[test]
    fn given_no_webhook_when_a_hunt_starts_then_nothing_is_queued_and_the_world_is_still_shown() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        bench.worker.world_seen(world_with("None", &["Whales"]));
        assert!(bench.posted.borrow().is_empty());
        assert_eq!(bench.worker.scout.line.as_deref(), Some("Rain \u{b7} Night \u{b7} Autumn \u{b7} Whales"));
    }

    #[test]
    fn given_an_address_that_is_no_discord_webhook_when_a_hunt_starts_then_nothing_is_queued() {
        let mut bench = bench_with_webhook();
        bench.worker.settings.discord_webhook.0 = "https://example.invalid/api/webhooks/1/token".into();
        bench.worker.world_seen(world_with("None", &["Whales"]));
        assert!(bench.posted.borrow().is_empty());
    }

    #[test]
    fn given_a_zone_named_after_the_player_when_it_is_pinged_then_the_name_is_not_in_the_message() {
        let mut bench = bench_with_webhook();
        let zone = format!("{}'s Hunt", crate::fakegame::PLAYER_NAME);
        bench.worker.world_seen(world_with("None", &[zone.as_str()]));
        assert_eq!(bench.posted_titles(), ["Hunt running: [player]'s Hunt"]);
        assert!(!bench.posted.borrow()[0].1.to_string().contains(crate::fakegame::PLAYER_NAME));
    }

    #[test]
    fn given_a_rare_catch_when_its_row_is_written_then_it_is_pinged_and_a_common_one_is_not() {
        let mut bench = bench_with_webhook();
        bench.worker.write_row(written_catch("12%", ""));
        assert!(bench.posted.borrow().is_empty());
        bench.worker.write_row(written_catch("1/60,000", ""));
        bench.worker.write_row(written_catch("1/12,000", "Shiny"));
        assert_eq!(bench.posted_titles(), ["Rare catch: Big Trout", "Rare catch: Big Trout"]);
        assert_eq!(bench.posted.borrow()[0].1["content"], format!("<@{DISCORD_USER}>"));
        bench.worker.settings.ping_rare_catches = false;
        bench.worker.write_row(written_catch("1/60,000", ""));
        assert_eq!(bench.posted.borrow().len(), 2);
    }

    #[test]
    fn given_the_summary_is_on_when_the_macro_stops_then_one_summary_is_queued_with_the_rarest_fish() {
        let mut bench = bench_with_webhook();
        bench.worker.settings.ping_session_summary = true;
        bench.worker.settings.ping_rare_catches = false;
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::Start);
        assert!(bench.worker.is_running());
        bench.worker.write_row(written_catch("12%", ""));
        bench.worker.write_row(written_catch("1/60,000", "Shiny"));
        let _ = bench.worker.on_command(t0 + secs(3600.0), Command::Stop);
        assert_eq!(bench.posted_titles(), ["Session summary"]);
        let fields = bench.posted.borrow()[0].1["embeds"][0]["fields"].clone();
        let field = |name: &str| fields.as_array().and_then(|all| all.iter().find(|field| field["name"] == name)).map(|field| field["value"].clone());
        assert_eq!(field("Runtime"), Some(json!("1:00:00")));
        assert_eq!(field("Caught"), Some(json!("2")));
        assert_eq!(field("Lost"), Some(json!("0")));
        assert_eq!(field("Per hour"), Some(json!("2")));
        assert_eq!(field("Rarest fish"), Some(json!("Shiny Big Trout, 2.5kg (1/60,000)")));
        let _ = bench.worker.on_command(t0 + secs(3601.0), Command::Stop);
        assert_eq!(bench.posted.borrow().len(), 1, "a stop while already off sends no second summary");
    }

    #[test]
    fn given_a_run_that_ends_or_stalls_by_itself_then_it_is_told_once_and_a_stop_by_the_player_never() {
        let mut bench = bench_with_webhook();
        let (_glass, _cast) = link_hand_cast(&mut bench);
        bench.worker.settings.mode = Mode::Rod;
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        bench.worker.watch_for_stall(t0);
        bench.worker.watch_for_stall(t0 + secs(299.0));
        assert!(bench.posted.borrow().is_empty());
        bench.worker.watch_for_stall(t0 + secs(301.0));
        bench.worker.watch_for_stall(t0 + secs(900.0));
        assert_eq!(bench.posted_titles(), ["Nothing caught for 5 minutes"], "told once");
        bench.worker.stop_macro(t0 + secs(901.0), StopReason::Fault("the player bar has a bad value".into()));
        assert_eq!(bench.posted_titles().last().map(String::as_str), Some("The macro stopped"));
        assert_eq!(bench.posted.borrow().len(), 2);
        assert!(bench.worker.on_command(t0 + secs(902.0), Command::Start).is_continue());
        assert!(bench.worker.on_command(t0 + secs(903.0), Command::Stop).is_continue());
        assert_eq!(bench.posted.borrow().len(), 2, "the player knows about their own stop");
    }

    #[test]
    fn given_a_target_fish_when_a_goal_is_full_then_it_is_told() {
        let mut bench = bench_with_webhook();
        bench.worker.settings.ping_rare_catches = false;
        bench.worker.settings.target_fish = "trout".into();
        bench.worker.settings.target_goal = 2;
        for _ in 0..3 {
            bench.worker.write_row(written_catch("12%", ""));
        }
        assert_eq!(bench.posted_titles(), ["2 x trout"]);
        assert_eq!((bench.worker.stats.caught_of("Trout"), bench.worker.stats.caught_of("whale")), (3, 0));
    }

    #[test]
    fn given_the_summary_is_off_when_the_macro_stops_then_nothing_is_queued() {
        let mut bench = bench_with_webhook();
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::Start);
        let _ = bench.worker.on_command(t0 + secs(60.0), Command::Stop);
        assert!(bench.posted.borrow().is_empty());
    }

    #[test]
    fn given_the_send_test_button_when_pressed_then_a_test_goes_out_only_with_a_webhook_set() {
        let mut bench = bench();
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::TestDiscord);
        assert!(bench.posted.borrow().is_empty());
        assert_eq!(bench.worker.note.as_deref(), Some(NO_WEBHOOK_NOTE));
        bench.worker.settings.discord_webhook.0 = WEBHOOK.into();
        let _ = bench.worker.on_command(t0, Command::TestDiscord);
        assert_eq!(bench.posted_titles(), ["Test message"]);
        assert_eq!(bench.worker.note.as_deref(), Some(DISCORD_TEST_NOTE));
    }

    #[test]
    fn given_a_world_read_in_flight_when_the_worker_steps_then_the_next_read_waits_five_seconds() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let reads = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&reads);
        bench.worker.deps.world = Arc::new(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Some(world_with("Shiny Surge", &["Whales"]))
        });
        let t0 = bench.t0;
        bench.worker.work(t0);
        assert!(bench.worker.scout.pending.is_some(), "the read was started on its own thread");
        for _ in 0..400 {
            if bench.worker.scout.line.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
            bench.worker.work(t0 + secs(0.01));
        }
        assert_eq!(bench.worker.scout.line.as_deref(), Some("Rain \u{b7} Night \u{b7} Autumn \u{b7} Shiny Surge \u{b7} Whales"));
        bench.worker.work(t0 + secs(4.9));
        assert!(bench.worker.scout.pending.is_none(), "no second read inside five seconds");
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        bench.worker.work(t0 + secs(5.0));
        assert!(bench.worker.scout.pending.is_some(), "the next read starts once five seconds are over");
    }

    #[test]
    fn given_the_macro_is_off_and_fisch_is_not_joined_when_the_worker_steps_then_no_world_read_starts() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        bench.worker.attach = AttachStatus::JoinFisch;
        bench.worker.work(bench.t0);
        assert!(bench.worker.scout.pending.is_none());
        bench.worker.attach = AttachStatus::Attached;
        bench.worker.work(bench.t0);
        assert!(bench.worker.scout.pending.is_some(), "attached is enough: the macro need not run");
        assert!(!bench.worker.is_running());
    }

    #[test]
    fn given_a_totem_and_low_power_then_both_are_due_and_the_refill_only_at_night() {
        use crate::settings::TotemRule;
        let mut bench = bench();
        bench.worker.settings.auto_totem = true;
        bench.worker.settings.totems = vec![TotemRule { name: "Sundial Totem".into(), ..TotemRule::default() }];
        bench.worker.settings.auto_recharge = true;
        bench.worker.settings.mode = Mode::Rod;
        bench.worker.recharge.power = Some(0.0);
        let _ = bench.worker.scout.watch.observe(WorldState { cycle: "Night".into(), ..WorldState::default() });
        let t0 = bench.t0;
        assert!(bench.worker.totem_due(t0));
        assert!(bench.worker.recharge_due(t0));
        let _ = bench.worker.scout.watch.observe(WorldState { cycle: "Day".into(), ..WorldState::default() });
        assert!(!bench.worker.recharge_due(t0), "the altar only enchants at night");
    }

    /// A bench whose rod swapper is on, wants the Trident Rod, holds the Noiseform, and read the world a minute
    /// before `t0`.
    fn rod_swap_bench() -> (Bench, Instant) {
        use crate::settings::RodRule;
        let mut bench = bench();
        bench.worker.settings.rod_swap = true;
        bench.worker.settings.mode = Mode::Rod;
        bench.worker.settings.rod_rules = vec![RodRule { rod: "Trident Rod".into(), ..RodRule::default() }];
        bench.worker.rod_swap.equipped = Some("Noiseform".into());
        let _ = bench.worker.scout.watch.observe(WorldState { cycle: "Day".into(), weather: "Clear".into(), ..WorldState::default() });
        let t0 = bench.t0 + ROD_SWAP_WORLD_SETTLE;
        bench.worker.rod_swap.world_since = Some(bench.t0);
        (bench, t0)
    }

    #[test]
    fn given_the_rod_swapper_on_then_a_swap_is_due_only_while_another_rod_is_wanted() {
        let (mut bench, t0) = rod_swap_bench();
        assert!(bench.worker.rod_swap_due(t0));
        assert_eq!(bench.worker.rod_swap.wanted.as_ref().map(|pick| pick.rod.as_str()), Some("Trident Rod"));
        bench.worker.rod_swap.equipped = Some("trident rod".into());
        assert!(!bench.worker.rod_swap_due(t0), "the wanted rod is already equipped");
        bench.worker.rod_swap.equipped = Some("Noiseform".into());
        bench.worker.rod_swap.retry_at = Some(t0 + secs(300.0));
        assert!(!bench.worker.rod_swap_due(t0 + secs(1.0)), "a failed swap waits for its retry");
        assert!(bench.worker.rod_swap_due(t0 + secs(300.0)));
        bench.worker.settings.rod_swap = false;
        assert!(!bench.worker.rod_swap_due(t0 + secs(300.0)), "switched off");
        bench.worker.settings.rod_swap = true;
        bench.worker.rod_swap.equipped = None;
        assert!(!bench.worker.rod_swap_due(t0 + secs(300.0)), "with no equipped rod read nothing is swapped");
    }

    #[test]
    fn given_an_unread_or_fresh_world_when_a_rule_needs_it_then_no_swap_is_decided() {
        let (mut bench, t0) = rod_swap_bench();
        bench.worker.settings.rod_rules[0].weather = "Clear".into();
        bench.worker.rod_swap.world_since = None;
        assert!(!bench.worker.rod_swap_due(t0), "the world was only just read");
        assert!(!bench.worker.rod_swap_due(t0 + secs(9.0)));
        assert!(bench.worker.rod_swap_due(t0 + secs(10.0)), "ten seconds after the first read");
        bench.worker.scout.reset(t0);
        assert!(!bench.worker.rod_swap_due(t0 + secs(11.0)), "an unread world decides nothing");
        assert!(bench.worker.rod_swap.world_since.is_none());
    }

    #[test]
    fn given_a_rule_that_asks_nothing_of_the_world_when_started_then_it_swaps_at_once() {
        let (mut bench, t0) = rod_swap_bench();
        bench.worker.scout.reset(t0);
        bench.worker.rod_swap.world_since = None;
        assert!(bench.worker.rod_swap_due(t0), "any time, any weather: no world read is needed");
    }

    #[test]
    fn given_two_rods_taking_one_minute_turns_then_each_is_kept_one_minute_not_three() {
        use crate::settings::RodRule;
        let (mut bench, t0) = rod_swap_bench();
        bench.worker.settings.rod_rules =
            ["Castbound", "Noiseform"].map(|rod| RodRule { rod: rod.into(), every_min: 1, ..RodRule::default() }).to_vec();
        bench.worker.rod_swap.equipped = Some("Noiseform".into());
        assert!(bench.worker.rod_swap_due(t0));
        bench.worker.on_rod_swap_outcome(t0, rodswap::Outcome::Swapped { rod: "Castbound".into() }, false);
        assert_eq!(bench.worker.rod.current(), Some("Castbound"), "its profile holds from the first cast");
        assert!(!bench.worker.rod_swap_due(t0 + secs(50.0)));
        assert!(bench.worker.rod_swap_due(t0 + secs(61.0)));
        assert_eq!(bench.worker.rod_swap.wanted.as_ref().map(|pick| pick.rod.as_str()), Some("Noiseform"));
    }

    #[test]
    fn given_a_swapped_rod_when_a_lower_rule_wants_another_then_it_is_kept_three_minutes() {
        use crate::settings::{RodRule, TimeOfDay};
        let (mut bench, t0) = rod_swap_bench();
        bench.worker.settings.rod_rules =
            vec![RodRule { rod: "Night Rod".into(), time: TimeOfDay::Night, ..RodRule::default() }, RodRule { rod: "Trident Rod".into(), ..RodRule::default() }];
        assert!(bench.worker.rod_swap_due(t0));
        bench.worker.on_rod_swap_outcome(t0, rodswap::Outcome::Swapped { rod: "Trident Rod".into() }, false);
        // Someone swaps by hand; the lower rule waits out the dwell.
        bench.worker.rod_swap.equipped = Some("Noiseform".into());
        assert!(!bench.worker.rod_swap_due(t0 + secs(60.0)), "kept 3 minutes");
        assert!(bench.worker.rod_swap_due(t0 + secs(180.0)));
        // A higher rule does not wait.
        bench.worker.rod_swap.equipped = Some("Trident Rod".into());
        bench.worker.on_rod_swap_outcome(t0 + secs(180.0), rodswap::Outcome::Swapped { rod: "Trident Rod".into() }, false);
        let _ = bench.worker.scout.watch.observe(WorldState { cycle: "Night".into(), weather: "Clear".into(), ..WorldState::default() });
        assert!(bench.worker.rod_swap_due(t0 + secs(181.0)), "night: the top rule wants its rod at once");
    }

    #[test]
    fn given_three_failed_swaps_to_one_rod_then_its_rules_are_off_until_the_next_start() {
        let (mut bench, t0) = rod_swap_bench();
        for round in 0..3 {
            let at = t0 + secs(400.0 * f64::from(round));
            assert!(bench.worker.rod_swap_due(at), "round {round}");
            bench.worker.on_rod_swap_outcome(at, rodswap::Outcome::Failed { reason: "x".into() }, false);
        }
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("3 times in a row")), "{:?}", bench.worker.note);
        assert!(!bench.worker.rod_swap_due(t0 + secs(5000.0)), "the rule is off");
        bench.worker.attach = AttachStatus::Attached;
        let _ = bench.worker.on_command(t0 + secs(5000.0), Command::Start);
        assert!(bench.worker.rod_swap.blocked.is_empty(), "a Start gives it its chances again");
    }

    #[test]
    fn given_a_due_swap_when_the_chores_run_then_the_rod_switch_goes_first() {
        let (mut bench, t0) = rod_swap_bench();
        assert!(bench.worker.rod_swap_due(t0));
        bench.worker.begin_rod_swap();
        assert_eq!(bench.worker.rod_swap.task.as_ref().map(rodswap::Task::rod), Some("Trident Rod"));
        assert_eq!(bench.worker.chore_line().as_deref(), Some("Swapping to the Trident Rod"));
        bench.worker.attach = AttachStatus::Attached;
        let _ = bench.worker.on_command(t0, Command::Start);
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("chore under way")), "Start waits for the swap");
        // The macro is off, so the run is called off with its clean-up and no failure is counted.
        bench.worker.advance_rod_swap(t0);
        assert!(bench.worker.rod_swap.task.is_none());
        assert!(bench.worker.rod_swap.retry_at.is_none() && bench.worker.rod_swap.failures.is_none());
    }

    #[test]
    fn given_a_swap_under_way_when_the_user_stops_then_it_is_called_off() {
        let (mut bench, t0) = rod_swap_bench();
        assert!(bench.worker.rod_swap_due(t0));
        bench.worker.begin_rod_swap();
        let _ = bench.worker.on_command(t0, Command::Stop);
        assert!(bench.worker.rod_swap.task.is_none());
    }

    #[test]
    fn given_two_ready_totems_when_one_is_due_then_the_top_one_goes_first_and_the_next_after_it() {
        use crate::settings::{TimeOfDay, TotemRule};
        let mut bench = bench();
        bench.worker.settings.auto_totem = true;
        bench.worker.settings.totems = vec![
            TotemRule { name: "Sundial Totem".into(), ..TotemRule::default() },
            TotemRule { name: "Night Only Totem".into(), time: TimeOfDay::Night, ..TotemRule::default() },
            TotemRule { name: "Aurora Totem".into(), every_min: 30, ..TotemRule::default() },
        ];
        let t0 = bench.t0;
        assert!(bench.worker.totem_due(t0));
        assert_eq!(bench.worker.totems.current.as_deref(), Some("Sundial Totem"));
        bench.worker.totems.keepers.get_mut("sundial totem").expect("kept").used(t0, Some(&crate::world::WorldState::default()));
        assert!(!bench.worker.totem_due(t0 + secs(1.0)), "the Sundial's effect is still being learned");
        bench.worker.totems.keepers.get_mut("sundial totem").expect("kept").used(t0, None);
        assert!(bench.worker.totem_due(t0 + secs(1.0)));
        assert_eq!(bench.worker.totems.current.as_deref(), Some("Aurora Totem"), "the night one waits for night");
        bench.worker.settings.totems.swap(0, 2);
        bench.worker.totems.keepers.get_mut("aurora totem").expect("kept").used(t0, None);
        assert!(!bench.worker.totem_due(t0 + secs(2.0)), "both used, and no night read");
    }

    #[test]
    fn given_no_enchant_target_when_enchanting_is_asked_then_nothing_starts() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        bench.worker.attach = AttachStatus::Attached;
        let _ = bench.worker.on_command(bench.t0, Command::Enchant);
        assert!(bench.worker.enchanting.is_none() && !bench.worker.is_running());
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("enchant you want")), "{:?}", bench.worker.note);
    }

    #[test]
    fn given_appraise_mode_when_f1_is_pressed_then_it_appraises_and_f1_stops_it() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        bench.worker.attach = AttachStatus::Attached;
        bench.worker.settings.auto_appraise = true;
        bench.worker.settings.appraise_mutations = vec!["Albino".into()];
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_some() && bench.worker.is_running(), "{:?}", bench.worker.note);
        let _ = bench.worker.on_command(bench.t0, Command::Start);
        assert!(bench.worker.machine.status().phase == Phase::Off, "fishing does not start over an appraise run");
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_none() && !bench.worker.is_running());
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("Appraising stopped by you")), "{:?}", bench.worker.note);
    }

    /// An attached owner bench with a rule to stop at, in Appraise mode when `mode` is true.
    fn appraise_mode_bench(mode: bool) -> (Bench, Rc<Glass>) {
        let mut bench = bench();
        let glass = link_to(&mut bench, &fisch_tree(false));
        bench.worker.settings.auto_appraise = mode;
        bench.worker.settings.appraise_mutations = vec!["Albino".into()];
        (bench, glass)
    }

    #[test]
    fn given_appraise_mode_on_when_f1_is_pressed_then_appraise_starts_not_fishing_and_f1_again_stops_it() {
        let (mut bench, glass) = appraise_mode_bench(true);
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_some(), "{:?}", bench.worker.note);
        assert!(bench.worker.machine.status().phase == Phase::Off && !bench.worker.hunter.is_running());
        assert_eq!(glass.fronted.get(), 0, "F1 is pressed in Roblox: nothing to bring to the front");
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_none() && !bench.worker.is_running());
    }

    #[test]
    fn given_appraise_mode_on_when_start_is_pressed_in_the_app_then_roblox_comes_to_the_front_and_appraise_starts() {
        let (mut bench, glass) = appraise_mode_bench(true);
        glass.behind.set(true);
        glass.right_behind.set(true);
        let _ = bench.worker.on_command(bench.t0, Command::Start);
        assert_eq!(glass.fronted.get(), 1);
        assert!(bench.worker.note.is_none(), "{:?}", bench.worker.note);
        assert!(bench.worker.appraising.is_some() && bench.worker.machine.status().phase == Phase::Off, "{:?}", bench.worker.note);
        // F1 from behind (another window in front) does not pull Roblox up.
        let (mut bench, glass) = appraise_mode_bench(true);
        glass.behind.set(true);
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert_eq!(glass.fronted.get(), 0);
    }

    #[test]
    fn given_enchant_is_pressed_in_the_app_then_roblox_comes_to_the_front_but_never_past_another_app() {
        let pressed = |right_behind: bool| {
            let mut bench = bench();
            let glass = link_to(&mut bench, &fisch_tree(false));
            bench.worker.settings.enchant_targets = "Long".into();
            glass.behind.set(true);
            glass.right_behind.set(right_behind);
            let _ = bench.worker.on_command(bench.t0, Command::Enchant);
            (glass.fronted.get(), bench.worker.enchanting.is_some(), bench.worker.note.clone())
        };
        assert_eq!(pressed(true), (1, true, None));
        assert_eq!(pressed(false), (0, false, Some(CLICK_INTO_ROBLOX_NOTE.into())));
    }

    #[test]
    fn given_appraise_mode_off_when_start_is_pressed_in_the_app_then_roblox_comes_to_the_front_and_fishing_starts() {
        let (mut bench, glass) = appraise_mode_bench(false);
        glass.behind.set(true);
        glass.right_behind.set(true);
        let _ = bench.worker.on_command(bench.t0, Command::Start);
        assert_eq!(glass.fronted.get(), 1);
        assert!(bench.worker.appraising.is_none() && bench.worker.machine.status().phase != Phase::Off);
        let (mut bench, glass) = appraise_mode_bench(false);
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_none() && bench.worker.machine.status().phase != Phase::Off);
        assert_eq!(glass.fronted.get(), 0);
    }

    #[test]
    fn given_roblox_not_right_behind_the_app_when_start_is_pressed_then_it_stays_behind_and_the_run_waits_for_a_click() {
        for mode in [true, false] {
            let (mut bench, glass) = appraise_mode_bench(mode);
            glass.behind.set(true);
            let _ = bench.worker.on_command(bench.t0, Command::Start);
            assert_eq!(glass.fronted.get(), 0, "another window is between: Roblox is not pulled past it");
            assert!(bench.worker.is_running() && bench.worker.appraising.is_some() == mode, "the run starts and waits");
            assert_eq!(bench.worker.note.as_deref(), Some(CLICK_INTO_ROBLOX_NOTE));
        }
    }

    #[test]
    fn given_an_appraise_run_when_appraise_mode_is_turned_off_then_the_run_stops() {
        let (mut bench, _glass) = appraise_mode_bench(true);
        let _ = bench.worker.on_command(bench.t0, Command::Toggle);
        assert!(bench.worker.appraising.is_some());
        let off = Settings { auto_appraise: false, ..bench.worker.settings.clone() };
        let _ = bench.worker.on_command(bench.t0, Command::SetSettings(Box::new(off)));
        assert!(bench.worker.appraising.is_none() && !bench.worker.is_running());
        assert!(bench.worker.note.as_deref().is_some_and(|note| note.contains("Appraise mode was turned off")), "{:?}", bench.worker.note);
    }

    #[test]
    fn given_appraise_mode_on_when_a_chore_is_due_then_it_does_not_start() {
        let (mut bench, _glass) = appraise_mode_bench(false);
        let now = bench.t0;
        bench.worker.settings.auto_aquarium = true;
        let _ = bench.worker.on_command(now, Command::Toggle);
        // The first tick after a Start looks for a cast already on screen; chores wait for it.
        let _ = bench.worker.with_io(|machine, io| machine.tick(now, io));
        bench.worker.feeding.watch_until = None;
        bench.worker.settings.auto_appraise = true;
        bench.worker.feeding.catch_ready = true;
        bench.worker.start_feeding_if_due(now + secs(36_000.0));
        assert!(bench.worker.feeding.task.is_none());
        assert_eq!(bench.worker.chores.running(), None);
        bench.worker.settings.auto_appraise = false;
        bench.worker.start_feeding_if_due(now + secs(36_000.0));
        assert!(bench.worker.feeding.task.is_some() || bench.worker.chores.running().is_some(), "with the mode off the same feeding starts");
    }

    #[test]
    fn given_an_enchant_run_when_f1_or_the_button_is_pressed_then_it_stops() {
        for command in [Command::Toggle, Command::Enchant] {
            let mut bench = bench();
            link_to(&mut bench, &fisch_tree(false));
            bench.worker.attach = AttachStatus::Attached;
            bench.worker.settings.enchant_targets = "Storming".into();
            let _ = bench.worker.on_command(bench.t0, Command::Enchant);
            assert!(bench.worker.enchanting.is_some() && bench.worker.is_running());
            let _ = bench.worker.on_command(bench.t0, Command::Start);
            assert!(bench.worker.machine.status().phase == Phase::Off, "fishing does not start over an enchant run");
            let _ = bench.worker.on_command(bench.t0, command);
            assert!(bench.worker.enchanting.is_none() && !bench.worker.is_running());
        }
    }

    #[test]
    fn given_a_failed_world_read_when_the_worker_steps_then_the_macro_goes_on_and_nothing_is_shown() {
        let mut bench = bench();
        link_to(&mut bench, &fisch_tree(false));
        let t0 = bench.t0;
        let _ = bench.worker.on_command(t0, Command::Start);
        bench.worker.work(t0);
        thread::sleep(Duration::from_millis(50));
        bench.worker.work(t0 + secs(0.01));
        assert!(bench.worker.is_running());
        assert_eq!(bench.worker.scout.line, None);
        assert_eq!(bench.worker.note, None);
    }

    #[test]
    fn given_a_known_world_when_roblox_is_detached_or_a_server_is_joined_then_it_is_forgotten() {
        let mut bench = bench_with_webhook();
        bench.worker.world_seen(world_with("None", &[]));
        assert!(bench.worker.scout.line.is_some());
        bench.worker.on_log_event(bench.t0, LogEvent::JoinLoaded { place_id: 1, universe_id: 2 });
        assert!(bench.worker.scout.line.is_none() && bench.worker.scout.watch.state().is_none());
        bench.worker.world_seen(world_with("None", &[]));
        bench.worker.detach(bench.t0);
        assert!(bench.worker.scout.line.is_none());
    }

    /// Links the worker to a Fisch game that has the Nuke minigame, hidden. The bytes stay at hand to show it.
    fn link_nuke(bench: &mut Bench) -> (Rc<Glass>, crate::fakegame::Baked, crate::game::NukeParts) {
        let mut tree = fisch_tree(false);
        let parts = crate::game::add_nuke(&mut tree);
        let (game, baked) = tree.bake();
        let glass = link_to(bench, &Tree::fisch());
        bench.worker.link.as_mut().expect("linked").memory = MemoryGame::new(game);
        (glass, baked, parts)
    }

    fn show_nuke(baked: &crate::fakegame::Baked, parts: &crate::game::NukeParts, angle: f32) {
        baked.set_rect(parts.marker, crate::game::NUKE_ON_SCREEN);
        crate::game::set_nuke_angle(baked, parts.pointer, angle);
    }

    fn hide_nuke(baked: &crate::fakegame::Baked, parts: &crate::game::NukeParts) {
        baked.set_rect(parts.marker, crate::instance::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        crate::game::set_nuke_angle(baked, parts.pointer, 0.0);
    }

    #[test]
    fn given_the_macro_is_stopped_when_the_nuke_minigame_comes_up_then_it_is_balanced_at_once() {
        let mut bench = bench();
        let (_glass, baked, parts) = link_nuke(&mut bench);
        let t0 = bench.t0;
        let now = work_for(&mut bench, t0, 0.2);
        assert!(!bench.worker.nuke.is_active());
        assert_eq!(bench.worker.pace(&mut Pacer::default(), now), NUKE_WATCH);
        show_nuke(&baked, &parts, 30.0);
        bench.worker.work(now + secs(0.01));
        assert!(bench.worker.nuke.is_active());
        assert_eq!(bench.worker.nuke.taps(), 1, "the first tap goes out on the first tick it is seen");
        assert_eq!(bench.worker.pace(&mut Pacer::default(), now), TICK);
        let now = work_for(&mut bench, now + secs(0.01), 1.0);
        assert!(bench.worker.nuke.taps() > 5, "it keeps pressing while the needle stays out: {}", bench.worker.nuke.taps());
        hide_nuke(&baked, &parts);
        work_for(&mut bench, now, 0.5);
        assert!(!bench.worker.nuke.is_active());
        assert!(!bench.sent.borrow().contains(&"down"));
    }

    #[test]
    fn given_the_setting_is_off_or_roblox_is_behind_when_the_nuke_minigame_is_up_then_nothing_is_pressed() {
        let mut bench = bench();
        let (glass, baked, parts) = link_nuke(&mut bench);
        bench.worker.settings.auto_nuke_balance = false;
        show_nuke(&baked, &parts, 40.0);
        let t0 = bench.t0;
        let now = work_for(&mut bench, t0, 1.0);
        assert!(!bench.worker.nuke.is_active(), "off reads nothing");
        assert!(bench.sent.borrow().is_empty(), "{:?}", bench.sent.borrow());
        bench.worker.settings.auto_nuke_balance = true;
        glass.behind.set(true);
        work_for(&mut bench, now, 1.0);
        assert!(bench.worker.nuke.is_active());
        assert_eq!(bench.worker.nuke.taps(), 0);
        assert!(!bench.sent.borrow().contains(&"key"));
    }

    #[test]
    fn given_a_cast_under_way_when_the_nuke_minigame_comes_up_then_the_button_is_let_go_and_the_next_cast_waits_for_its_end() {
        let mut bench = bench();
        let (_glass, baked, parts) = link_nuke(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        let now = work_for(&mut bench, t0, 0.5);
        assert_eq!(bench.sent.borrow().last(), Some(&"down"), "the cast is held");
        let before = bench.sent.borrow().len();
        show_nuke(&baked, &parts, -30.0);
        let now = work_for(&mut bench, now, 2.0);
        {
            let sent = bench.sent.borrow();
            assert_eq!(sent[before], "up", "the button goes up before the first tap: {:?}", &sent[before..]);
            assert!(sent[before + 1..].iter().all(|&what| what == "key"), "only taps while it is up: {:?}", &sent[before..]);
        }
        assert!(bench.worker.nuke.taps() > 5);
        assert!(bench.worker.is_running(), "the macro waits, it is not stopped");
        hide_nuke(&baked, &parts);
        work_for(&mut bench, now, 1.0);
        assert!(!bench.worker.nuke.is_active());
        assert!(bench.sent.borrow()[before..].contains(&"down"), "the cast starts over after the minigame");
    }

    #[test]
    fn given_a_feeding_run_when_the_nuke_minigame_comes_up_then_the_run_waits_and_the_needle_is_balanced() {
        let mut bench = bench();
        let (_glass, baked, parts) = link_nuke(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        bench.worker.feeding.watch_until = None;
        bench.worker.feeding.task = Some(Task::new());
        show_nuke(&baked, &parts, 25.0);
        let before = bench.sent.borrow().len();
        work_for(&mut bench, t0, 1.0);
        assert!(bench.worker.feeding.task.is_some(), "the run is paused, not ended");
        assert!(bench.worker.nuke.taps() > 5);
        assert!(bench.sent.borrow()[before..].iter().all(|&what| what == "key" || what == "up"), "{:?}", &bench.sent.borrow()[before..]);
    }

    #[test]
    fn given_a_nuke_round_when_its_result_shows_only_after_the_gauge_left_then_it_is_read_from_the_game() {
        use crate::nuke::{Evidence, Verdict};
        let shown_as = |verdict: Option<Verdict>| match verdict {
            Some(Verdict::Shown { evidence, after_gauge: Some(_) }) => Some(evidence),
            _ => None,
        };
        // "Challenge completed!" comes on with Center already below the screen.
        let mut first = bench();
        let (_glass, baked, parts) = link_nuke(&mut first);
        show_nuke(&baked, &parts, 5.0);
        let t0 = first.t0;
        let now = work_for(&mut first, t0, 1.0);
        hide_nuke(&baked, &parts);
        baked.set_rect(parts.center, crate::instance::Rect { x: 205.0, y: 3174.0, w: 1638.0, h: 410.0 });
        let now = work_for(&mut first, now, 1.0);
        assert!(!first.worker.nuke.is_active(), "the rest of the macro goes on meanwhile");
        assert!(first.worker.nuke.wants_signals() && first.worker.nuke.last_result().is_none());
        baked.set_visible(parts.finished, true);
        work_for(&mut first, now, 0.2);
        assert_eq!(shown_as(first.worker.nuke.last_result()), Some(Evidence::FinishedLabel));
        // The Success sound, then the Fail sound, after the gauge left.
        for (sound, evidence) in [(parts.success, Evidence::SuccessSound), (parts.fail, Evidence::FailSound)] {
            let mut each = bench();
            let (_glass, baked, again) = link_nuke(&mut each);
            show_nuke(&baked, &again, 5.0);
            let t0 = each.t0;
            let now = work_for(&mut each, t0, 1.0);
            hide_nuke(&baked, &again);
            let now = work_for(&mut each, now, 0.5);
            baked.set_playing(sound, true);
            work_for(&mut each, now, 0.2);
            assert_eq!(shown_as(each.worker.nuke.last_result()), Some(evidence));
        }
        // Nothing shows: unknown after the wait, not lost.
        let mut last = bench();
        let (_glass, baked, again) = link_nuke(&mut last);
        show_nuke(&baked, &again, 5.0);
        let t0 = last.t0;
        let now = work_for(&mut last, t0, 1.0);
        hide_nuke(&baked, &again);
        work_for(&mut last, now, 4.0);
        assert_eq!(last.worker.nuke.last_result(), Some(Verdict::Unknown));
        assert!(!last.worker.nuke.wants_signals());
    }

    #[test]
    fn given_a_harpoon_hunt_when_the_nuke_minigame_comes_up_then_it_is_balanced_first() {
        let mut bench = bench();
        let (_glass, baked, parts) = link_nuke(&mut bench);
        start_harpoon(&mut bench);
        show_nuke(&baked, &parts, 35.0);
        let t0 = bench.t0;
        work_for(&mut bench, t0, 1.0);
        assert!(bench.worker.hunter.is_running(), "the hunt waits");
        assert!(bench.worker.nuke.taps() > 5);
        assert!(!bench.sent.borrow().contains(&"down"));
    }
    /// The parts of a fake Fisch game that a cast made by hand shows: the shake button and the reel.
    struct HandCast {
        baked: crate::fakegame::Baked,
        button: usize,
        reel: usize,
        filled: usize,
    }

    impl HandCast {
        fn shake(&self, shown: bool) {
            self.baked.set_visible(self.button, shown);
        }

        fn reel(&self, shown: bool) {
            self.baked.set_enabled(self.reel, shown);
        }

        fn fill(&self) {
            self.baked.set_rect(self.filled, crate::instance::Rect { x: 100.0, y: 450.0, w: 800.0, h: 10.0 });
        }
    }

    /// Links the worker to a Fisch game with a hidden shake button and a reel that is off, in Proactive mode.
    fn link_hand_cast(bench: &mut Bench) -> (Rc<Glass>, HandCast) {
        let rect = |x, y, w, h| crate::instance::Rect { x, y, w, h };
        let mut tree = fisch_tree(false);
        let shake = tree.add(tree.player_gui, "ScreenGui", "shakeui");
        let zone = tree.add(shake, "Frame", "safezone");
        let button = tree.add(zone, "ImageButton", "default");
        tree.spec(button).rect = rect(450.0, 200.0, 100.0, 100.0);
        tree.spec(button).visible = false;
        let reel = tree.add(tree.player_gui, "ScreenGui", "reel");
        tree.spec(reel).enabled = false;
        let track = tree.add(reel, "Frame", "bar");
        tree.spec(track).rect = rect(100.0, 400.0, 800.0, 40.0);
        let fish = tree.add(track, "Frame", "fish");
        tree.spec(fish).rect = rect(480.0, 400.0, 40.0, 40.0);
        let player_bar = tree.add(track, "Frame", "playerbar");
        tree.spec(player_bar).rect = rect(300.0, 400.0, 240.0, 40.0);
        let progress = tree.add(track, "Frame", "progress");
        tree.spec(progress).rect = rect(100.0, 450.0, 800.0, 10.0);
        let filled = tree.add(progress, "Frame", "bar");
        tree.spec(filled).rect = rect(100.0, 450.0, 200.0, 10.0);
        let (game, baked) = tree.bake();
        let glass = link_to(bench, &Tree::fisch());
        bench.worker.link.as_mut().expect("linked").memory = MemoryGame::new(game);
        bench.worker.settings.mode = Mode::Proactive;
        (glass, HandCast { baked, button, reel, filled })
    }

    fn line(bench: &mut Bench, now: Instant) -> String {
        bench.worker.publish(now);
        status_line(&bench.worker.outlets.shared.lock().expect("snapshot").clone())
    }

    #[test]
    fn given_proactive_watching_when_a_hand_cast_shakes_then_the_shake_and_reel_are_played_and_handed_back_without_a_cast() {
        let mut bench = bench();
        let (_glass, cast) = link_hand_cast(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        assert!(bench.worker.watching && bench.worker.is_running());
        let now = work_for(&mut bench, t0, 0.3);
        assert!(bench.sent.borrow().is_empty(), "nothing is pressed while no cast shows: {:?}", bench.sent.borrow());
        assert_eq!(line(&mut bench, now), "Proactive: waiting for your cast or shot");
        cast.shake(true);
        let now = work_for(&mut bench, now, 0.3);
        assert!(bench.worker.machine.is_taken_over());
        assert_eq!(bench.worker.machine.status().phase, Phase::Shake);
        assert!(bench.sent.borrow().contains(&"key"), "the shake is pressed: {:?}", bench.sent.borrow());
        assert_eq!(line(&mut bench, now), "Proactive: reeling");
        cast.shake(false);
        cast.reel(true);
        let now = work_for(&mut bench, now, 0.5);
        assert_eq!(bench.worker.machine.status().phase, Phase::Fishing);
        assert!(bench.sent.borrow().contains(&"down"), "the reel is steered");
        cast.fill();
        let now = work_for(&mut bench, now, 0.2);
        cast.reel(false);
        let now = work_for(&mut bench, now, 0.5);
        assert!(!bench.worker.machine.is_taken_over(), "handed back after the reel");
        assert!(bench.worker.watching, "still watching for the next cast");
        assert_eq!(bench.worker.machine.status().phase, Phase::Off);
        let mouse: Vec<_> = bench.sent.borrow().iter().copied().filter(|&what| what == "down" || what == "up").collect();
        assert_eq!(mouse.last(), Some(&"up"), "the button is up at the end");
        let before = bench.sent.borrow().len();
        let now = work_for(&mut bench, now, 3.0);
        assert_eq!(bench.sent.borrow().len(), before, "no cast and nothing else after the hand-back: {:?}", &bench.sent.borrow()[before..]);
        assert_eq!(bench.worker.stats.caught(), 1, "the catch is counted");
        assert_eq!(line(&mut bench, now), "Proactive: waiting for your cast or shot");
        cast.shake(true);
        work_for(&mut bench, now, 0.1);
        assert!(bench.worker.machine.is_taken_over(), "the next cast is taken over again");
    }

    #[test]
    fn given_proactive_watching_when_a_hand_cast_is_already_reeling_then_the_reel_is_taken_over() {
        let mut bench = bench();
        let (_glass, cast) = link_hand_cast(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Toggle).is_continue());
        cast.reel(true);
        work_for(&mut bench, t0, 0.2);
        assert!(bench.worker.machine.is_taken_over());
        assert_eq!(bench.worker.machine.status().phase, Phase::Fishing);
    }

    #[test]
    fn given_proactive_mode_when_not_watching_or_behind_or_in_appraise_mode_then_a_hand_cast_is_left_alone() {
        let mut bench = bench();
        let (glass, cast) = link_hand_cast(&mut bench);
        cast.shake(true);
        let t0 = bench.t0;
        let now = work_for(&mut bench, t0, 0.5);
        assert!(!bench.worker.machine.is_taken_over(), "not watching");
        glass.behind.set(true);
        assert!(bench.worker.on_command(now, Command::Toggle).is_continue());
        let now = work_for(&mut bench, now, 0.5);
        assert!(!bench.worker.machine.is_taken_over(), "Roblox is not in front");
        glass.behind.set(false);
        bench.worker.settings.auto_appraise = true;
        work_for(&mut bench, now, 0.5);
        assert!(!bench.worker.machine.is_taken_over(), "Appraise mode");
        assert!(!bench.sent.borrow().iter().any(|&what| what != "up"), "{:?}", bench.sent.borrow());
    }

    #[test]
    fn given_a_shake_taken_over_when_roblox_leaves_the_front_and_comes_back_then_the_shake_goes_on() {
        let mut bench = bench();
        let (glass, cast) = link_hand_cast(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        cast.shake(true);
        let now = work_for(&mut bench, t0, 0.3);
        assert!(bench.worker.machine.is_taken_over());
        glass.behind.set(true);
        let now = work_for(&mut bench, now, 0.3);
        bench.worker.note = Some(CLICK_INTO_ROBLOX_NOTE.into());
        glass.behind.set(false);
        work_for(&mut bench, now, 0.3);
        assert!(bench.worker.machine.is_taken_over(), "not handed back half done");
        assert_eq!(bench.worker.machine.status().phase, Phase::Shake);
        assert_eq!(bench.worker.note, None, "Roblox is in front, so the note goes");
    }

    #[test]
    fn given_a_run_stopped_by_a_bad_read_then_it_starts_again_by_itself_unless_the_player_stops_it() {
        let mut bench = bench();
        let (_glass, _cast) = link_hand_cast(&mut bench);
        bench.worker.settings.mode = Mode::Rod;
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        let bad = || StopReason::Fault("the player bar has a bad value".into());
        bench.worker.stop_macro(t0, bad());
        assert!(!bench.worker.is_running());
        let now = work_for(&mut bench, t0, 0.5);
        assert!(!bench.worker.is_running(), "it waits a second");
        let now = work_for(&mut bench, now, 0.7);
        assert!(bench.worker.is_running(), "it goes on by itself");
        bench.worker.stop_macro(now, bad());
        let now = work_for(&mut bench, now, 2.0);
        assert!(!bench.worker.is_running(), "the second stop in a row waits longer");
        assert!(bench.worker.on_command(now, Command::Stop).is_continue());
        let now = work_for(&mut bench, now, 6.0);
        assert!(!bench.worker.is_running(), "Stop calls it off");
        assert!(bench.worker.on_command(now, Command::Start).is_continue());
        bench.worker.stop_macro(now, StopReason::User);
        assert_eq!(bench.worker.resume.at, None, "a stop by the player is a stop");
        assert!(!Resume::follows(&StopReason::Fault("you're not in Fisch".into())) && !Resume::follows(&StopReason::Disconnected));
    }

    #[test]
    fn given_a_panic_while_proactive_watches_then_the_run_ends_for_real() {
        let mut bench = bench();
        let (_glass, _cast) = link_hand_cast(&mut bench);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Start).is_continue());
        bench.worker.after_panic(t0);
        assert!(!bench.worker.watching && bench.worker.runtime.started.is_none(), "the session timer stops too");
    }

    #[test]
    fn given_a_swap_the_player_interrupts_then_the_rod_keeps_its_chances() {
        let (mut bench, t0) = rod_swap_bench();
        for round in 0..4 {
            let at = t0 + secs(400.0 * f64::from(round));
            assert!(bench.worker.rod_swap_due(at), "round {round}");
            bench.worker.on_rod_swap_outcome(at, rodswap::Outcome::Failed { reason: "Roblox is not in front".into() }, false);
        }
        assert!(bench.worker.rod_swap.blocked.is_empty());
    }

    #[test]
    fn given_harpoon_mode_when_a_hand_cast_shakes_then_it_is_left_alone() {
        let mut bench = bench();
        let (_glass, cast) = link_hand_cast(&mut bench);
        bench.worker.settings.mode = Mode::Harpoon;
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Toggle).is_continue());
        assert!(bench.worker.hunter.is_running() && !bench.worker.watching);
        cast.shake(true);
        work_for(&mut bench, t0, 0.5);
        assert!(!bench.worker.machine.is_taken_over());
    }

    #[test]
    fn given_a_takeover_when_f1_is_pressed_then_watching_stops_and_the_button_goes_up() {
        let mut bench = bench();
        let (_glass, cast) = link_hand_cast(&mut bench);
        bench.worker.settings.dynamic.shake_mode = ShakeMode::Enter;
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Toggle).is_continue());
        cast.reel(true);
        let now = work_for(&mut bench, t0, 0.3);
        assert!(bench.worker.machine.is_taken_over());
        assert!(bench.worker.on_command(now, Command::Toggle).is_continue());
        assert!(!bench.worker.watching && !bench.worker.is_running() && !bench.worker.machine.is_taken_over());
        assert_eq!(bench.sent.borrow().last(), Some(&"up"));
        let before = bench.sent.borrow().len();
        let now = work_for(&mut bench, now, 0.5);
        assert_eq!(bench.sent.borrow().len(), before, "nothing more once off");
        assert_eq!(line(&mut bench, now), "Ready");
        assert!(bench.worker.on_command(now, Command::Toggle).is_continue());
        assert!(bench.worker.watching, "F1 turns the watch on again");
    }

    #[test]
    fn given_rod_mode_when_f1_is_pressed_mid_reel_then_the_reel_is_taken_over_and_f1_stops_it_with_the_button_up() {
        let mut bench = bench();
        let (_glass, cast) = link_hand_cast(&mut bench);
        bench.worker.settings.mode = Mode::Rod;
        cast.reel(true);
        let t0 = bench.t0;
        assert!(bench.worker.on_command(t0, Command::Toggle).is_continue());
        assert!(bench.worker.is_running() && !bench.worker.watching);
        let now = work_for(&mut bench, t0, 0.3);
        assert_eq!(bench.worker.machine.status().phase, Phase::Fishing);
        assert!(!bench.worker.machine.is_taken_over());
        assert!(bench.sent.borrow().contains(&"down"), "the reel is steered: {:?}", bench.sent.borrow());
        assert!(bench.worker.on_command(now, Command::Toggle).is_continue());
        assert!(!bench.worker.is_running());
        assert_eq!(bench.sent.borrow().last(), Some(&"up"));
    }
}
