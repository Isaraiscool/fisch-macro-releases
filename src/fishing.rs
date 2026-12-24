// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! The fishing loop as a state machine. It owns no I/O: the game, the window and the input sink are handed in
//! on every call, and every wait is a deadline against the `now` of that call.

use std::fmt;
use std::time::{Duration, Instant};

use crate::catchlog;
use crate::coords::{self, ClientRect, ScreenPoint};
use crate::error::{ReadFault, StopReason};
use crate::input::{InputError, InputSink, Key, MouseLatch};
use crate::instance::{self, Rect};
use crate::reel::{BeamSnapshot, Hazard, Note, ReelController, ReelDecision, ReelSnapshot};
use crate::settings::{Config, MIN_CAST_TIMEOUT_MS, ShakeMode};
use crate::window::GameWindow;

/// How long faults may go on without a clean tick before the run stops. Long enough for the moments the game
/// rebuilds its GUI between phases, short enough that the macro never sits blind.
const FAULT_LIMIT: Duration = Duration::from_millis(525);
/// No real hold in the shake or the reel lasts this long, so a button down this long is stuck.
const MAX_HOLD: Duration = Duration::from_secs(20);
/// Added to the cast timeout for the watchdog while charging, so the timeout logic always acts first.
const CAST_HOLD_GRACE: Duration = Duration::from_secs(2);
/// The reel GUI must be gone this long before the catch is counted. It can drop out for a frame or two.
const REEL_END_GRACE: Duration = Duration::from_millis(100);
/// The reel GUI may stay up this long without readable bars (animations at its start and end).
const BARS_MISSING_GRACE: Duration = Duration::from_secs(3);
/// A reel that closes with its progress at least this high was caught even short of the completion threshold:
/// logged reels that closed at 85 % and 99.1 % after a full Perfect Catch length were catches, lost ones end near 0 %.
const CAUGHT_AT_PROGRESS: f32 = 50.0;
/// How long a shake click stays down: a little over one 60 Hz frame, so the game sees it on at least one frame.
const SHAKE_CLICK_HOLD: Duration = Duration::from_millis(20);
/// A fish or bar may read this far outside the track before the value is called garbage.
const TRACK_SLACK: f32 = 0.1;
const MAX_PERCENT: f32 = 100.0;

/// A start-up key and how long the game needs afterwards.
#[derive(Clone, Copy)]
struct KeyWait {
    key: Key,
    wait: Duration,
}

/// Roblox needs a few frames to switch UI navigation on.
const UI_NAVIGATION: KeyWait = KeyWait { key: Key::Backslash, wait: Duration::from_millis(50) };
/// The tool must arrive in the character's hand before a cast click means anything.
const TOOL: KeyWait = KeyWait { key: Key::T, wait: Duration::from_millis(200) };
const ROD_SLOT: KeyWait = KeyWait { key: Key::Digit1, wait: Duration::from_millis(75) };

/// The reel bars as fractions of the track: 0 is its left end, 1 its right end.
#[derive(Debug, Clone, PartialEq)]
pub struct ReelBars {
    pub fish: f32,
    pub bar_center: f32,
    pub bar_width: f32,
    pub known_destination: Option<f32>,
    pub beams: Option<BeamSnapshot>,
    pub hazards: Vec<Hazard>,
    /// Pinion's Aria's falling Notes. Empty for every other rod.
    pub notes: Vec<Note>,
    /// Resonance is on: the fish follows the bar.
    pub resonance: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReelState {
    pub gui_visible: bool,
    pub bars: Option<ReelBars>,
    pub progress_percent: Option<f32>,
}

/// The shake button in GUI pixels, with the viewport those pixels are in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShakeButton {
    pub rect: Rect,
    pub viewport: (f32, f32),
}

/// What one look at the cast power showed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PowerRead {
    /// The character could not be read, so nothing is known. Nothing may be pressed on that account.
    Unknown,
    /// The character is there and has no power bar yet.
    NoBar,
    Percent(f32),
}

pub trait FishingGame {
    fn check_session(&mut self) -> Result<(), ReadFault>;
    fn power_percent(&mut self) -> Result<PowerRead, ReadFault>;
    fn forget_power_bar(&mut self);
    fn reel(&mut self) -> Result<ReelState, ReadFault>;
    /// `Ok(None)` means no button is on screen. Read fresh on every call, because the button moves.
    fn shake_button(&mut self) -> Result<Option<ShakeButton>, ReadFault>;
    /// `None` when the character could not be read. Unknown means nothing may be pressed on that account.
    fn is_tool_equipped(&mut self) -> Option<bool>;
    fn is_rod_equipped(&mut self) -> Option<bool>;
}

/// Everything one call may touch.
pub struct Io<'a> {
    pub game: &'a mut dyn FishingGame,
    pub window: &'a dyn GameWindow,
    pub input: &'a mut dyn InputSink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Off,
    Casting,
    Casted,
    Shake,
    Fishing,
    Done,
}

/// How the shake of one catch went. `mode` is `None` when no shake button was ever seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShakeTiming {
    pub mode: Option<ShakeMode>,
    pub duration: Duration,
}

impl ShakeTiming {
    pub fn to_record(self) -> catchlog::Shake {
        let mode = self.mode.map_or(NO_SHAKE_LABEL, shake_mode_label);
        catchlog::Shake { mode: mode.to_string(), duration: self.duration }
    }
}

pub const NO_SHAKE_LABEL: &str = "None";

pub fn shake_mode_label(mode: ShakeMode) -> &'static str {
    match mode {
        ShakeMode::Enter => "Enter",
        ShakeMode::Click => "Click",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MacroEvent {
    CastStarted,
    CastReleased { power: f32 },
    CastTimedOut,
    ShakeStarted,
    ReelStarted,
    ReelEnded { success: bool, duration: Duration, shake: Option<ShakeTiming> },
    Paused,
    Resumed,
    Stopped(StopReason),
}

/// The reel as the preview draws it, in track fractions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReelView {
    pub fish: f32,
    pub bar_center: f32,
    pub bar_width: f32,
    pub destination: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub phase: Phase,
    pub paused: bool,
    pub power: Option<f32>,
    pub progress: Option<f32>,
    pub reel: Option<ReelView>,
    pub stop_reason: Option<String>,
}

/// Why a tick could not go on: a read that failed, or input that Windows refused.
enum Failure {
    Read(ReadFault),
    Input(InputError),
}

impl From<ReadFault> for Failure {
    fn from(fault: ReadFault) -> Self {
        Failure::Read(fault)
    }
}

impl From<InputError> for Failure {
    fn from(error: InputError) -> Self {
        Failure::Input(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Read(fault) => fault.fmt(f),
            Failure::Input(error) => error.fmt(f),
        }
    }
}

type Outcome = Result<(), Failure>;

/// What is known about the cast cycle in progress. A fresh cycle starts with all of it empty.
#[derive(Default)]
struct Cycle {
    /// The cursor was put on the game for this cast.
    cursor_placed: bool,
    /// The hand was checked for the rod before this cast (and 1 pressed when it held something else).
    rod_checked: bool,
    cast_started: Option<Instant>,
    power_bar_seen: bool,
    cast_released: Option<Instant>,
    shake_phase_started: Option<Instant>,
    /// When a shake button was first seen, and the shake mode at that moment.
    first_button: Option<(Instant, ShakeMode)>,
    last_shake: Option<Instant>,
    /// When the last shake click went down.
    click_down: Option<Instant>,
    reel_started: Option<Instant>,
    shake: Option<ShakeTiming>,
    won: bool,
    /// Since when the reel GUI has been gone.
    gone_since: Option<Instant>,
    /// Since when the reel GUI has been up without readable bars.
    bars_missing_since: Option<Instant>,
    /// Unreadable bars were logged in this reel.
    bars_missing_logged: bool,
    /// The last progress read in this reel.
    last_progress: Option<f32>,
}

pub struct Macro {
    config: Config,
    controller: Box<dyn ReelController>,
    latch: MouseLatch,
    phase: Phase,
    paused: bool,
    stop_reason: Option<String>,
    /// When the first fault since the last clean tick happened.
    fault_since: Option<Instant>,
    /// A start-up key was sent and the game needs until then to act on it.
    wait_until: Option<Instant>,
    /// Once per run: the tool in hand was checked.
    tool_checked: bool,
    /// Once per run: the cursor was brought into the game window.
    /// Survives stop and start. Only `forget_ui_navigation` clears it.
    ui_navigation_on: bool,
    cycle: Cycle,
    power: Option<f32>,
    progress: Option<f32>,
    reel_view: Option<ReelView>,
    /// The events of the call in progress.
    events: Vec<MacroEvent>,
    /// The reel under way, one CSV row a tick, for the trace file written when it ends.
    trace: Vec<String>,
    /// Proactive mode: this run is a cast the player made by hand. It plays out the shake and the reel only and
    /// never casts. A stop clears it.
    taken_over: bool,
    /// A Start was pressed and the first focused ticks look for a cast already on screen (a shake or a reel) to
    /// take over before casting. Counts the ticks that saw one: two in a row are needed.
    adopt: Option<u8>,
}

/// The header of a reel trace file.
pub const TRACE_HEADER: &str = "ms,fish,bar,bar_width,held,hold,aim,destination,progress";
/// Rows kept per reel: over a minute of ticks.
const TRACE_ROWS: usize = 10_000;

impl Macro {
    /// The trace of the last reel, as CSV rows without the header. Empty once taken.
    pub fn take_trace(&mut self) -> Vec<String> {
        std::mem::take(&mut self.trace)
    }

    /// The Requiem rod is equipped, or no longer is.
    pub fn set_requiem(&mut self, on: bool) {
        self.controller.set_requiem(on);
        self.latch.set_press_gap(on.then_some(crate::reel::MIN_PRESS_GAP));
    }

    /// The equipped rod's profile for the reel, or the default when none applies. Called every tick, like
    /// `set_requiem`, so a controller made fresh at a start gets it again at once.
    pub fn set_rod_profile(&mut self, profile: crate::reel::ReelProfile) {
        self.controller.set_rod_profile(profile);
    }

    pub fn new(config: Config, controller: Box<dyn ReelController>) -> Self {
        Self {
            config,
            controller,
            latch: MouseLatch::default(),
            phase: Phase::Off,
            paused: false,
            stop_reason: None,
            fault_since: None,
            wait_until: None,
            tool_checked: false,
            ui_navigation_on: false,
            cycle: Cycle::default(),
            power: None,
            progress: None,
            reel_view: None,
            events: Vec::new(),
            trace: Vec::new(),
            taken_over: false,
            adopt: None,
        }
    }

    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    /// Only while Off. A running macro keeps the controller it has.
    pub fn set_controller(&mut self, controller: Box<dyn ReelController>) {
        if self.phase == Phase::Off {
            self.controller = controller;
        }
    }

    /// A new Roblox process starts with UI navigation off.
    pub fn forget_ui_navigation(&mut self) {
        self.ui_navigation_on = false;
    }

    /// Sends no input: the first focused tick does the start-up key presses.
    pub fn start(&mut self, _now: Instant, io: &mut Io) -> Vec<MacroEvent> {
        if self.phase == Phase::Off {
            self.stop_reason = None;
            self.fault_since = None;
            self.paused = false;
            self.tool_checked = false;
            self.wait_until = None;
            self.power = None;
            self.progress = None;
            self.enter_casting(io);
            self.adopt = Some(0);
        }
        std::mem::take(&mut self.events)
    }

    /// Proactive mode: takes over a cast the player made by hand, at its shake (or its reel, which the shake
    /// phase passes to on the next tick). Only while Off. The cast timeout counts from now. In Enter mode UI
    /// navigation is turned on first if this Roblox has not had it yet.
    pub fn take_over(&mut self, now: Instant, io: &mut Io) -> Vec<MacroEvent> {
        if self.phase == Phase::Off {
            self.stop_reason = None;
            self.fault_since = None;
            self.paused = false;
            self.tool_checked = false;
            self.wait_until = None;
            self.power = None;
            self.progress = None;
            self.adopt_cast(now, io);
            self.taken_over = true;
        }
        std::mem::take(&mut self.events)
    }

    /// Plays out a cast already in the water from its shake (or its reel, which the shake phase passes to on the
    /// next look). The cast timeout counts from now. In Enter mode UI navigation is turned on first if this Roblox
    /// has not had it yet.
    fn adopt_cast(&mut self, now: Instant, io: &mut Io) {
        self.adopt = None;
        self.controller.reset();
        self.clear_cycle();
        self.cycle.cursor_placed = true;
        self.cycle.cast_released = Some(now);
        self.cycle.shake_phase_started = Some(now);
        self.phase = Phase::Shake;
        self.events.push(MacroEvent::ShakeStarted);
        if self.config.shake_mode == ShakeMode::Enter && !self.ui_navigation_on {
            match io.input.tap_key(UI_NAVIGATION.key) {
                Ok(()) => self.ui_navigation_on = true,
                Err(error) => log::warn!("Take-over: the UI navigation key was refused ({error})"),
            }
        }
    }

    /// The first focused ticks after a Start: true while a shake or a reel already on screen is being confirmed,
    /// so nothing is cast. Two looks in a row adopt it; one look with nothing ends the check and the cast goes on.
    fn adopt_on_start(&mut self, now: Instant, io: &mut Io) -> Result<bool, Failure> {
        let Some(seen) = self.adopt else { return Ok(false) };
        if self.phase != Phase::Casting || self.cycle.cast_started.is_some() {
            self.adopt = None;
            return Ok(false);
        }
        // A read error leaves the check pending: the tick fails and the next one looks again.
        let reeling = io.game.reel().map(|reel| reel.gui_visible && reel.bars.is_some())?;
        let shaking = !reeling && io.game.shake_button()?.is_some();
        if !reeling && !shaking {
            self.adopt = None;
            return Ok(false);
        }
        if seen == 0 {
            self.adopt = Some(1);
            return Ok(true);
        }
        log::info!("Start: took over the {} already on screen", if reeling { "reel" } else { "shake" });
        self.adopt_cast(now, io);
        Ok(false)
    }

    /// Proactive mode: the run is a cast the player made by hand, taken over by `take_over`.
    pub fn is_taken_over(&self) -> bool {
        self.taken_over
    }

    /// Proactive mode: gives the cast back to the player. Like a stop, but with no stop event and no stop reason.
    pub fn hand_back(&mut self, now: Instant, io: &mut Io) {
        self.halt(now, StopReason::User, io);
        self.events.clear();
        self.stop_reason = None;
    }

    /// Something else than fishing starts: why the last fishing run ended is no longer news.
    pub fn forget_stop_reason(&mut self) {
        self.stop_reason = None;
    }

    pub fn stop(&mut self, now: Instant, reason: StopReason, io: &mut Io) -> Vec<MacroEvent> {
        self.halt(now, reason, io);
        std::mem::take(&mut self.events)
    }

    pub fn tick(&mut self, now: Instant, io: &mut Io) -> Vec<MacroEvent> {
        if let Err(failure) = self.run_tick(now, io) {
            self.on_failure(now, io, &failure);
        }
        std::mem::take(&mut self.events)
    }

    pub fn status(&self) -> Status {
        Status {
            phase: self.phase,
            paused: self.paused,
            power: self.power,
            progress: self.progress,
            reel: self.reel_view,
            stop_reason: self.stop_reason.clone(),
        }
    }

    /// Whether the left button is still believed down. After a stop this means Windows refused the release.
    pub fn is_mouse_down(&self) -> bool {
        self.latch.is_holding()
    }

    /// Sends the mouse up again, for a release that Windows refused. Roblox need not be in front for it.
    pub fn release_mouse(&mut self, now: Instant, input: &mut dyn InputSink) -> Result<(), InputError> {
        self.latch.force_release(now, input)
    }

    /// The only moment another task may take over the mouse.
    pub fn at_cast_boundary(&self) -> bool {
        self.phase == Phase::Casting && self.adopt.is_none() && !self.latch.is_holding() && !self.cycle.power_bar_seen
    }

    /// Does nothing while Off: a restart must never start a macro that was stopped.
    pub fn restart_cast_cycle(&mut self, now: Instant, io: &mut Io) -> Vec<MacroEvent> {
        if self.phase != Phase::Off
            && let Err(failure) = self.fresh_cycle(now, io)
        {
            self.on_failure(now, io, &failure);
        }
        std::mem::take(&mut self.events)
    }

    fn run_tick(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.enforce_max_hold(now, self.hold_limit(), &mut *io.input)?;
        if self.phase == Phase::Off || !self.focus_guard(now, io)? {
            return Ok(());
        }
        // A cast taken over is never cast again: past its shake and reel the caller hands it back.
        if self.taken_over && !matches!(self.phase, Phase::Shake | Phase::Fishing) {
            return Ok(());
        }
        io.game.check_session()?;
        if self.adopt_on_start(now, io)? {
            return Ok(());
        }
        match self.phase {
            Phase::Off => {}
            Phase::Casting => self.casting(now, io)?,
            Phase::Casted => self.casted(now, io)?,
            Phase::Shake => self.shake(now, io)?,
            Phase::Fishing => self.fishing(now, io)?,
            Phase::Done => self.fresh_cycle(now, io)?,
        }
        self.fault_since = None;
        Ok(())
    }

    /// How long the button may stay down in the current phase.
    fn hold_limit(&self) -> Duration {
        match self.phase {
            Phase::Off | Phase::Done => Duration::ZERO,
            Phase::Casting => self.cast_timeout() + CAST_HOLD_GRACE,
            Phase::Casted | Phase::Shake | Phase::Fishing => MAX_HOLD,
        }
    }

    fn cast_timeout(&self) -> Duration {
        Duration::from_millis(self.config.cast_timeout_ms.max(MIN_CAST_TIMEOUT_MS))
    }

    /// Whether Roblox is in front. Handles the moments focus is lost and regained.
    fn focus_guard(&mut self, now: Instant, io: &mut Io) -> Result<bool, Failure> {
        let in_front = io.window.is_foreground();
        match (in_front, self.paused) {
            (false, false) => {
                self.fault_since = None;
                self.paused = true;
                self.events.push(MacroEvent::Paused);
                self.controller.reset();
                self.reel_view = None;
                self.latch.force_release(now, &mut *io.input)?;
            }
            (false, true) => {
                self.fault_since = None;
                self.latch.release(now, Duration::ZERO, &mut *io.input)?;
            }
            (true, true) => {
                // A shake taken over from the player goes on: a fresh cycle would hand it back unfinished.
                let kept = self.phase == Phase::Fishing || (self.taken_over && self.phase == Phase::Shake);
                if !kept {
                    self.fresh_cycle(now, io)?;
                }
                self.paused = false;
                self.events.push(MacroEvent::Resumed);
            }
            (true, false) => {}
        }
        Ok(in_front)
    }

    fn on_failure(&mut self, now: Instant, io: &mut Io, failure: &Failure) {
        if self.phase == Phase::Off {
            log::warn!("Fault while the macro is off: {failure}");
            return;
        }
        let released = match self.fault_since {
            None => self.latch.force_release(now, &mut *io.input),
            Some(_) => self.latch.release(now, Duration::ZERO, &mut *io.input),
        };
        if let Err(error) = released {
            log::warn!("Could not release the mouse after a fault: {error}");
        }
        let since = *self.fault_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= FAULT_LIMIT {
            self.halt(now, StopReason::Fault(failure.to_string()), io);
        }
    }

    fn halt(&mut self, now: Instant, reason: StopReason, io: &mut Io) {
        if let Err(error) = self.latch.force_release(now, &mut *io.input) {
            log::warn!("Could not release the mouse on stop: {error}");
        }
        self.controller.reset();
        if self.phase != Phase::Off {
            self.stop_reason = Some(reason.to_string());
            self.events.push(MacroEvent::Stopped(reason));
        }
        self.phase = Phase::Off;
        self.taken_over = false;
        self.adopt = None;
        self.paused = false;
        self.wait_until = None;
        self.fault_since = None;
        self.clear_cycle();
        self.power = None;
        self.progress = None;
    }

    fn clear_cycle(&mut self) {
        self.cycle = Cycle::default();
        self.reel_view = None;
    }

    /// The part of a fresh cycle that sends nothing.
    fn enter_casting(&mut self, io: &mut Io) {
        self.controller.reset();
        io.game.forget_power_bar();
        self.clear_cycle();
        self.phase = Phase::Casting;
    }

    fn fresh_cycle(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.force_release(now, &mut *io.input)?;
        self.enter_casting(io);
        Ok(())
    }

    fn tap_and_wait(&mut self, now: Instant, io: &mut Io, step: KeyWait) -> Outcome {
        io.input.tap_key(step.key)?;
        self.wait_until = Some(now + step.wait);
        Ok(())
    }

    /// The start-up steps of a cast cycle. True when the cast may begin. At most one key is sent per call.
    /// A step is marked done only after Windows took its input, so a refused key is sent again.
    fn prepare(&mut self, now: Instant, io: &mut Io) -> Result<bool, Failure> {
        if self.wait_until.is_some_and(|until| now < until) {
            return Ok(false);
        }
        self.wait_until = None;
        if !self.tool_checked
            && let Some(equipped) = io.game.is_tool_equipped()
        {
            if !equipped {
                self.tap_and_wait(now, io, TOOL)?;
            }
            self.tool_checked = true;
            if !equipped {
                return Ok(false);
            }
        }
        // Every cast: another item in the hand (a relic, a totem) would take the cast click, so the rod's slot is
        // pressed first.
        if !self.cycle.rod_checked {
            self.cycle.rod_checked = true;
            if io.game.is_tool_equipped() == Some(true) && io.game.is_rod_equipped() == Some(false) {
                self.tap_and_wait(now, io, ROD_SLOT)?;
                return Ok(false);
            }
        }
        // Every cast: the cast click lands where the cursor is, and a cursor left on another window (this app's
        // own, say) would click that window and take Roblox out of the front.
        if !self.cycle.cursor_placed {
            bring_cursor_in(io)?;
            self.cycle.cursor_placed = true;
        }
        if self.config.shake_mode == ShakeMode::Enter && !self.ui_navigation_on {
            self.tap_and_wait(now, io, UI_NAVIGATION)?;
            self.ui_navigation_on = true;
            return Ok(false);
        }
        Ok(true)
    }

    /// When the cast of this cycle started, once the start-up steps are done.
    fn cast_start(&mut self, now: Instant, io: &mut Io) -> Result<Option<Instant>, Failure> {
        if self.cycle.cast_started.is_none() {
            self.progress = None;
            if !self.prepare(now, io)? {
                return Ok(None);
            }
            self.cycle.cast_started = Some(now);
            self.events.push(MacroEvent::CastStarted);
        }
        Ok(self.cycle.cast_started)
    }

    fn casting(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let Some(started) = self.cast_start(now, io)? else {
            return Ok(());
        };
        let charging = now.saturating_duration_since(started);
        if charging < Duration::from_millis(self.config.pre_cast_delay_ms) {
            return Ok(());
        }
        let power = checked_power(io.game.power_percent()?)?;
        if power != PowerRead::Unknown {
            self.latch.hold(now, Duration::ZERO, &mut *io.input)?;
        }
        let timed_out = charging >= self.cast_timeout();
        match power {
            PowerRead::Percent(power) => {
                self.cycle.power_bar_seen = true;
                self.charge(now, io, (power, timed_out))
            }
            PowerRead::Unknown | PowerRead::NoBar if timed_out => self.timed_out_without_bar(now, io),
            PowerRead::Unknown | PowerRead::NoBar => {
                self.power = None;
                Ok(())
            }
        }
    }

    /// A cast with a power bar on screen. `reading` is the power and whether the cast timeout has passed.
    fn charge(&mut self, now: Instant, io: &mut Io, reading: (f32, bool)) -> Outcome {
        let (power, timed_out) = reading;
        if power >= self.config.cast_threshold() {
            self.power = Some(power);
            self.latch.force_release(now, &mut *io.input)?;
            self.cycle.cast_released = Some(now);
            self.events.push(MacroEvent::CastReleased { power });
            self.phase = Phase::Casted;
            return Ok(());
        }
        if timed_out {
            return self.cast_timed_out(now, io);
        }
        self.power = Some(power);
        Ok(())
    }

    fn timed_out_without_bar(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let rod = io.game.is_rod_equipped();
        self.cast_timed_out(now, io)?;
        if self.config.cast_on_timeout && rod == Some(false) && self.phase == Phase::Casting {
            self.tap_and_wait(now, io, ROD_SLOT)?;
        }
        Ok(())
    }

    fn cast_timed_out(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.events.push(MacroEvent::CastTimedOut);
        if self.config.cast_on_timeout {
            return self.fresh_cycle(now, io);
        }
        self.halt(now, StopReason::CastTimeout, io);
        Ok(())
    }

    fn casted(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let released = self.cycle.cast_released.unwrap_or(now);
        if now.saturating_duration_since(released) < Duration::from_millis(self.config.post_cast_delay_ms) {
            self.power = None;
            self.progress = None;
            self.latch.release(now, Duration::ZERO, &mut *io.input)?;
            return Ok(());
        }
        self.latch.force_release(now, &mut *io.input)?;
        self.cycle.shake_phase_started = Some(now);
        self.events.push(MacroEvent::ShakeStarted);
        self.phase = Phase::Shake;
        Ok(())
    }

    fn shake(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let reel = checked_reel(io.game.reel()?)?;
        if reel.gui_visible && reel.bars.is_some() {
            return self.begin_reel(now, io);
        }
        self.power = None;
        self.progress = None;
        self.end_click(now, io)?;
        match io.game.shake_button()? {
            None => self.latch.release(now, Duration::ZERO, &mut *io.input)?,
            Some(button) => self.shake_step(now, io, button)?,
        }
        let released = self.cycle.cast_released.unwrap_or(now);
        if now.saturating_duration_since(released) >= self.cast_timeout() {
            self.events.push(MacroEvent::CastTimedOut);
            self.fresh_cycle(now, io)?;
        }
        Ok(())
    }

    /// Lets a shake click go: at once in Enter mode, after the click hold in Click mode.
    fn end_click(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let held_long_enough = self.cycle.click_down.is_some_and(|down| now.saturating_duration_since(down) >= SHAKE_CLICK_HOLD);
        if self.config.shake_mode == ShakeMode::Enter || held_long_enough {
            self.latch.release(now, Duration::ZERO, &mut *io.input)?;
        }
        Ok(())
    }

    fn shake_step(&mut self, now: Instant, io: &mut Io, button: ShakeButton) -> Outcome {
        let mode = self.config.shake_mode;
        self.cycle.first_button.get_or_insert((now, mode));
        let interval = Duration::from_millis(self.config.shake_interval_ms);
        let due = self.cycle.last_shake.is_none_or(|last| now.saturating_duration_since(last) >= interval);
        if !due || self.latch.is_holding() {
            return Ok(());
        }
        match mode {
            ShakeMode::Enter => io.input.tap_key(Key::Enter)?,
            ShakeMode::Click => {
                let Some(client) = io.window.client_rect() else {
                    return Ok(());
                };
                io.input.move_cursor(click_point(button, client)?)?;
                self.latch.hold(now, Duration::ZERO, &mut *io.input)?;
                self.cycle.click_down = Some(now);
            }
        }
        self.cycle.last_shake = Some(now);
        Ok(())
    }

    fn begin_reel(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.force_release(now, &mut *io.input)?;
        self.controller.reset();
        self.cycle.reel_started = Some(now);
        self.cycle.shake = Some(match self.cycle.first_button {
            Some((seen, mode)) => ShakeTiming { mode: Some(mode), duration: now.saturating_duration_since(seen) },
            None => {
                let started = self.cycle.shake_phase_started.unwrap_or(now);
                ShakeTiming { mode: None, duration: now.saturating_duration_since(started) }
            }
        });
        self.phase = Phase::Fishing;
        self.events.push(MacroEvent::ReelStarted);
        self.trace.clear();
        Ok(())
    }

    fn fishing(&mut self, now: Instant, io: &mut Io) -> Outcome {
        let reel = checked_reel(io.game.reel()?)?;
        self.power = None;
        self.progress = reel.progress_percent;
        if reel.progress_percent.is_some() {
            self.cycle.last_progress = reel.progress_percent;
        }
        let complete = reel.progress_percent.is_some_and(|progress| progress >= self.config.completion_threshold);
        if complete && !self.cycle.won {
            self.latch.force_release(now, &mut *io.input)?;
            self.cycle.won = true;
            return Ok(());
        }
        match (self.cycle.won, reel.gui_visible, reel.bars) {
            (true, true, _) => self.wait_for_close(now, io),
            (_, false, _) => self.reel_gone(now, io),
            (false, true, Some(bars)) => self.steer(now, io, bars),
            (false, true, None) => self.bars_missing(now, io),
        }
    }

    fn action_delay(&self) -> Duration {
        Duration::from_millis(self.config.fishing_action_delay_ms)
    }

    /// The catch is won and the game is closing the reel. Nothing is pressed.
    fn wait_for_close(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.release(now, Duration::ZERO, &mut *io.input)?;
        self.controller.reset();
        self.reel_view = None;
        self.cycle.gone_since = None;
        self.cycle.bars_missing_since = None;
        Ok(())
    }

    fn steer(&mut self, now: Instant, io: &mut Io, bars: ReelBars) -> Outcome {
        self.cycle.gone_since = None;
        self.cycle.bars_missing_since = None;
        let ReelBars { fish, bar_center, bar_width, known_destination, beams, hazards, notes, resonance } = bars;
        let holding = self.latch.is_holding();
        let snapshot = ReelSnapshot { progress: self.progress, at: now, fish, bar_center, bar_width, holding, known_destination, beams, hazards, notes, resonance };
        let output = self.controller.decide(&snapshot);
        self.reel_view = Some(ReelView { fish, bar_center, bar_width, destination: output.destination });
        let tracing = self.trace.len() < TRACE_ROWS;
        // Deep logs only: nothing below is formatted unless the debug level is on.
        let logging = log::log_enabled!(target: crate::applog::TRACE_TARGET, log::Level::Debug);
        if tracing || logging {
            let ms = self.cycle.reel_started.map_or(0, |started| now.saturating_duration_since(started).as_millis());
            let progress = self.progress.map_or_else(String::new, |progress| format!("{progress:.1}"));
            let decision = if output.decision == ReelDecision::Hold { 1 } else { 0 };
            if logging {
                log::debug!(
                    target: crate::applog::TRACE_TARGET,
                    "Reel tick {ms} ms: fish {fish:.4}, bar {bar_center:.4} (width {bar_width:.4}), held {}, hold {decision}, aim {:.4}, destination {:.4}, progress {progress}",
                    u8::from(holding),
                    output.aim,
                    output.destination
                );
            }
            if tracing {
                self.trace.push(format!(
                    "{ms},{fish:.4},{bar_center:.4},{bar_width:.4},{},{decision},{:.4},{:.4},{progress}",
                    u8::from(holding),
                    output.aim,
                    output.destination
                ));
            }
        }
        match output.decision {
            ReelDecision::Hold => self.latch.hold(now, self.action_delay(), &mut *io.input)?,
            ReelDecision::Release => self.latch.release(now, self.action_delay(), &mut *io.input)?,
        }
        Ok(())
    }

    fn bars_missing(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.release(now, self.action_delay(), &mut *io.input)?;
        self.reel_view = None;
        self.cycle.gone_since = None;
        if !self.cycle.bars_missing_logged {
            self.cycle.bars_missing_logged = true;
            log::warn!("Reel: the bars could not be read, letting go until they can");
        }
        self.controller.bars_lost();
        let since = *self.cycle.bars_missing_since.get_or_insert(now);
        // A short miss keeps what the controller learned about the bar in this catch.
        if now.saturating_duration_since(since) < BARS_MISSING_GRACE {
            return Ok(());
        }
        self.controller.reset();
        log::warn!("The reel GUI stayed up without readable bars, counting the reel as ended");
        self.end_reel(now, io, since, self.cycle.won)
    }

    fn reel_gone(&mut self, now: Instant, io: &mut Io) -> Outcome {
        self.latch.release(now, self.action_delay(), &mut *io.input)?;
        self.controller.reset();
        self.reel_view = None;
        self.cycle.bars_missing_since = None;
        let since = *self.cycle.gone_since.get_or_insert(now);
        if now.saturating_duration_since(since) < REEL_END_GRACE {
            return Ok(());
        }
        let closed_high = self.cycle.last_progress.is_some_and(|progress| progress >= CAUGHT_AT_PROGRESS);
        if !self.cycle.won && closed_high {
            log::info!("The reel closed at {:.1} % progress: counted as caught", self.cycle.last_progress.unwrap_or_default());
        }
        self.end_reel(now, io, since, self.cycle.won || closed_high)
    }

    /// Ends the reel. `ended` is the moment it stopped running, which is before the grace ran out.
    fn end_reel(&mut self, now: Instant, io: &mut Io, ended: Instant, success: bool) -> Outcome {
        self.latch.force_release(now, &mut *io.input)?;
        self.phase = Phase::Done;
        let duration = ended.saturating_duration_since(self.cycle.reel_started.unwrap_or(ended));
        self.events.push(MacroEvent::ReelEnded { success, duration, shake: self.cycle.shake });
        Ok(())
    }
}

/// Moves a cursor that is outside the game window to its centre, so the cast click lands in Roblox.
/// Puts the cursor on the game when it is outside the window or over another window on top of it.
fn bring_cursor_in(io: &mut Io) -> Outcome {
    if let (Some(client), Some(cursor)) = (io.window.client_rect(), io.window.cursor())
        && (!coords::contains(client, cursor) || !io.window.shows_game_at(cursor))
    {
        io.input.move_cursor(game_spot(client, io.window))?;
    }
    Ok(())
}

/// A point in the client area where the game itself shows: the centre, or else one of a few spots around it.
fn game_spot(client: coords::ClientRect, window: &dyn GameWindow) -> ScreenPoint {
    let at = |fx: i32, fy: i32| ScreenPoint { x: client.x + client.w * fx / 8, y: client.y + client.h * fy / 8 };
    let spots = [at(4, 4), at(4, 6), at(6, 4), at(2, 4), at(6, 6), at(4, 2)];
    spots.into_iter().find(|&spot| window.shows_game_at(spot)).unwrap_or(spots[0])
}

fn checked_power(power: PowerRead) -> Result<PowerRead, ReadFault> {
    match power {
        PowerRead::Percent(value) if !(0.0..=MAX_PERCENT).contains(&value) => Err(ReadFault::BadValue("the cast power")),
        other => Ok(other),
    }
}

fn on_track(value: f32) -> bool {
    (-TRACK_SLACK..=1.0 + TRACK_SLACK).contains(&value)
}

fn bars_make_sense(bars: &ReelBars) -> bool {
    let width_fits = bars.bar_width > 0.0 && bars.bar_width <= 1.0 + TRACK_SLACK;
    on_track(bars.fish) && on_track(bars.bar_center) && width_fits && bars.known_destination.is_none_or(on_track)
}

/// The reel state when every number in it can be real. NaN fails every check.
fn checked_reel(reel: ReelState) -> Result<ReelState, ReadFault> {
    if reel.progress_percent.is_some_and(|progress| !(0.0..=MAX_PERCENT).contains(&progress)) {
        return Err(ReadFault::BadValue("the reel progress"));
    }
    if reel.bars.as_ref().is_some_and(|bars| !bars_make_sense(bars)) {
        return Err(ReadFault::BadValue("the reel bars"));
    }
    Ok(reel)
}

/// Where to click the shake button. It grows in around a fixed centre, so the centre is right from the start.
fn click_point(button: ShakeButton, client: ClientRect) -> Result<ScreenPoint, ReadFault> {
    const BAD: ReadFault = ReadFault::BadValue("the shake button");
    let rect = instance::valid_rect(button.rect).ok_or(BAD)?;
    let centre = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let point = coords::gui_to_screen(centre, client, button.viewport).ok_or(BAD)?;
    coords::contains(client, point).then_some(point).ok_or(BAD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catchlog::{CatchRecord, FishInfo};
    use crate::reel::ReelOutput;
    use crate::stats::SessionStats;
    use std::cell::Cell;
    use std::rc::Rc;

    const STEP_MS: u64 = 5;
    const VIEWPORT: (f32, f32) = (1000.0, 500.0);
    const CLIENT: ClientRect = ClientRect { x: 100, y: 50, w: 1000, h: 500 };

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Sent {
        Down,
        Up,
        Tap(Key),
        Move(i32, i32),
    }

    /// Records what Windows took. It refuses everything `refuses` accepts.
    #[derive(Default)]
    struct Pad {
        sent: Vec<Sent>,
        refuses: Option<fn(Sent) -> bool>,
    }

    impl Pad {
        fn send(&mut self, event: Sent) -> Result<(), InputError> {
            if self.refuses.is_some_and(|refuses| refuses(event)) {
                return Err(InputError::Refused(5));
            }
            self.sent.push(event);
            Ok(())
        }
    }

    impl InputSink for Pad {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            self.send(Sent::Down)
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            self.send(Sent::Up)
        }

        fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
            self.send(Sent::Tap(key))
        }

        fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
            self.send(Sent::Move(to.x, to.y))
        }
    }

    struct World {
        session: Result<(), ReadFault>,
        power: Result<Option<f32>, ReadFault>,
        reel: Result<ReelState, ReadFault>,
        button: Result<Option<ShakeButton>, ReadFault>,
        tool: Option<bool>,
        rod: Option<bool>,
        /// The character cannot be read, so the power read knows nothing.
        no_character: bool,
        forgets: usize,
    }

    impl FishingGame for World {
        fn check_session(&mut self) -> Result<(), ReadFault> {
            self.session.clone()
        }

        fn power_percent(&mut self) -> Result<PowerRead, ReadFault> {
            if self.no_character {
                return Ok(PowerRead::Unknown);
            }
            self.power.clone().map(|power| power.map_or(PowerRead::NoBar, PowerRead::Percent))
        }

        fn forget_power_bar(&mut self) {
            self.forgets += 1;
        }

        fn reel(&mut self) -> Result<ReelState, ReadFault> {
            self.reel.clone()
        }

        fn shake_button(&mut self) -> Result<Option<ShakeButton>, ReadFault> {
            self.button.clone()
        }

        fn is_tool_equipped(&mut self) -> Option<bool> {
            self.tool
        }

        fn is_rod_equipped(&mut self) -> Option<bool> {
            self.rod
        }
    }

    struct Screen {
        in_front: bool,
        client: Option<ClientRect>,
        cursor: Option<ScreenPoint>,
        /// Another window covers the game left of this x, as this app's own window may.
        covered_left_of: Option<i32>,
    }

    impl GameWindow for Screen {
        fn client_rect(&self) -> Option<ClientRect> {
            self.client
        }

        fn is_foreground(&self) -> bool {
            self.in_front
        }

        fn cursor(&self) -> Option<ScreenPoint> {
            self.cursor
        }

        fn shows_game_at(&self, point: ScreenPoint) -> bool {
            self.covered_left_of.is_none_or(|edge| point.x >= edge)
        }
    }

    struct Stub {
        decision: Rc<Cell<ReelDecision>>,
        resets: Rc<Cell<usize>>,
    }

    impl ReelController for Stub {
        fn reset(&mut self) {
            self.resets.set(self.resets.get() + 1);
        }

        fn decide(&mut self, _snapshot: &ReelSnapshot) -> ReelOutput {
            ReelOutput { decision: self.decision.get(), destination: 0.7, aim: 0.5 }
        }
    }

    fn no_reel() -> ReelState {
        ReelState { gui_visible: false, bars: None, progress_percent: None }
    }

    fn bars() -> ReelBars {
        ReelBars { fish: 0.4, bar_center: 0.5, bar_width: 0.3, known_destination: None, beams: None, hazards: Vec::new(), notes: Vec::new(), resonance: false }
    }

    fn reel_at(progress: f32) -> ReelState {
        ReelState { gui_visible: true, bars: Some(bars()), progress_percent: Some(progress) }
    }

    fn reel_without_bars() -> ReelState {
        ReelState { gui_visible: true, bars: None, progress_percent: Some(10.0) }
    }

    /// A square shake button with its top-left corner at (x, y), in GUI pixels.
    fn button(x: f32, y: f32, side: f32) -> ShakeButton {
        ShakeButton { rect: Rect { x, y, w: side, h: side }, viewport: VIEWPORT }
    }

    fn click_config() -> Config {
        Config { shake_mode: ShakeMode::Click, ..Config::dynamic() }
    }

    fn reel_ended(events: &[MacroEvent]) -> Option<&MacroEvent> {
        events.iter().find(|event| matches!(event, MacroEvent::ReelEnded { .. }))
    }

    fn count(events: &[MacroEvent], wanted: &MacroEvent) -> usize {
        events.iter().filter(|event| *event == wanted).count()
    }

    struct Rig {
        machine: Macro,
        world: World,
        screen: Screen,
        pad: Pad,
        now: Instant,
        decision: Rc<Cell<ReelDecision>>,
        resets: Rc<Cell<usize>>,
    }

    impl Rig {
        fn new() -> Self {
            Self::with(Config::dynamic())
        }

        fn with(config: Config) -> Self {
            let decision = Rc::new(Cell::new(ReelDecision::Release));
            let resets = Rc::new(Cell::new(0));
            let stub = Stub { decision: Rc::clone(&decision), resets: Rc::clone(&resets) };
            Self {
                machine: Macro::new(config, Box::new(stub)),
                world: World { session: Ok(()), power: Ok(None), reel: Ok(no_reel()), button: Ok(None), tool: Some(true), rod: Some(true), no_character: false, forgets: 0 },
                screen: Screen { in_front: true, client: Some(CLIENT), cursor: Some(ScreenPoint { x: 600, y: 300 }), covered_left_of: None },
                pad: Pad::default(),
                now: Instant::now(),
                decision,
                resets,
            }
        }

        fn stub(&self) -> Box<Stub> {
            Box::new(Stub { decision: Rc::clone(&self.decision), resets: Rc::clone(&self.resets) })
        }

        fn start(&mut self) -> Vec<MacroEvent> {
            let mut io = Io { game: &mut self.world, window: &self.screen, input: &mut self.pad };
            self.machine.start(self.now, &mut io)
        }

        fn stop(&mut self, reason: StopReason) -> Vec<MacroEvent> {
            let mut io = Io { game: &mut self.world, window: &self.screen, input: &mut self.pad };
            self.machine.stop(self.now, reason, &mut io)
        }

        /// Moves the clock one step and ticks once.
        fn step(&mut self) -> Vec<MacroEvent> {
            self.now += Duration::from_millis(STEP_MS);
            let mut io = Io { game: &mut self.world, window: &self.screen, input: &mut self.pad };
            self.machine.tick(self.now, &mut io)
        }

        /// Steps for `ms` milliseconds and returns every event of that time.
        fn run(&mut self, ms: u64) -> Vec<MacroEvent> {
            (0..ms / STEP_MS).flat_map(|_| self.step()).collect()
        }

        fn cast_to_shake(&mut self) {
            self.start();
            self.world.power = Ok(Some(50.0));
            self.run(100);
            assert_eq!(self.phase(), Phase::Casted);
            self.world.power = Ok(None);
            self.run(200);
            assert_eq!(self.phase(), Phase::Shake);
        }

        fn hook(&mut self) -> Vec<MacroEvent> {
            self.world.reel = Ok(reel_at(10.0));
            let events = self.step();
            assert_eq!(self.phase(), Phase::Fishing);
            events
        }

        fn phase(&self) -> Phase {
            self.machine.status().phase
        }

        fn mark(&self) -> usize {
            self.pad.sent.len()
        }

        fn since(&self, mark: usize) -> &[Sent] {
            &self.pad.sent[mark..]
        }

        fn sent(&self, wanted: Sent) -> usize {
            self.pad.sent.iter().filter(|sent| **sent == wanted).count()
        }

        fn last(&self) -> Option<Sent> {
            self.pad.sent.last().copied()
        }
    }

    #[test]
    fn start_sends_nothing_and_the_first_tick_only_switches_ui_navigation_on() {
        let mut rig = Rig::new();
        rig.start();
        assert!(rig.pad.sent.is_empty());
        assert!(!rig.machine.at_cast_boundary(), "no chore before the first look for a cast already out");
        rig.step();
        assert!(rig.machine.at_cast_boundary());
        assert_eq!(rig.pad.sent, [Sent::Tap(Key::Backslash)]);
        rig.run(40);
        assert_eq!(rig.pad.sent.len(), 1);
        let events = rig.run(15);
        assert!(events.contains(&MacroEvent::CastStarted));
        assert_eq!(rig.sent(Sent::Down), 1);
        assert!(!rig.machine.at_cast_boundary());
    }

    #[test]
    fn a_missing_tool_is_taken_out_before_anything_else() {
        let mut rig = Rig::new();
        rig.world.tool = Some(false);
        rig.start();
        rig.run(195);
        assert_eq!(rig.pad.sent, [Sent::Tap(Key::T)]);
        rig.run(10);
        assert_eq!(rig.pad.sent, [Sent::Tap(Key::T), Sent::Tap(Key::Backslash)]);
        rig.run(60);
        assert_eq!(rig.sent(Sent::Down), 1);
    }

    #[test]
    fn an_unknown_character_presses_no_tool_or_rod_key() {
        let mut rig = Rig::new();
        rig.world.tool = None;
        rig.world.rod = None;
        rig.start();
        let events = rig.run(15_100);
        assert!(events.contains(&MacroEvent::CastTimedOut));
        assert_eq!(rig.sent(Sent::Tap(Key::T)), 0);
        assert_eq!(rig.sent(Sent::Tap(Key::Digit1)), 0);
        rig.world.tool = Some(false);
        rig.run(15_100);
        assert_eq!(rig.sent(Sent::Tap(Key::T)), 1);
    }

    #[test]
    fn a_refused_start_up_input_is_sent_again() {
        let mut rig = Rig::new();
        rig.world.tool = Some(false);
        rig.screen.cursor = Some(ScreenPoint { x: 5, y: 5 });
        rig.pad.refuses = Some(|event| matches!(event, Sent::Tap(_)));
        rig.start();
        rig.run(300);
        rig.pad.refuses = Some(|event| matches!(event, Sent::Move(..)));
        rig.run(400);
        rig.pad.refuses = Some(|event| event == Sent::Tap(Key::Backslash));
        rig.run(100);
        assert_eq!(rig.phase(), Phase::Casting);
        rig.pad.refuses = None;
        rig.run(500);
        let taken: Vec<Sent> = rig.pad.sent.iter().copied().filter(|event| *event != Sent::Up).collect();
        assert_eq!(taken, [Sent::Tap(Key::T), Sent::Move(600, 300), Sent::Tap(Key::Backslash), Sent::Down]);
    }

    #[test]
    fn nothing_is_pressed_while_the_character_cannot_be_read() {
        let mut rig = Rig::new();
        rig.world.no_character = true;
        rig.start();
        rig.run(2_000);
        assert_eq!(rig.sent(Sent::Down), 0);
        assert_eq!(rig.phase(), Phase::Casting);
        assert_eq!(rig.machine.status().stop_reason, None);
        let events = rig.run(13_100);
        assert!(events.contains(&MacroEvent::CastTimedOut));
        assert_eq!(rig.sent(Sent::Down), 0);
        assert_eq!(rig.sent(Sent::Tap(Key::Digit1)), 0);
        rig.world.no_character = false;
        rig.run(500);
        assert_eq!(rig.sent(Sent::Down), 1);
    }

    #[test]
    fn a_refused_release_on_stop_leaves_the_button_known_as_down_until_a_retry_works() {
        let mut rig = Rig::new();
        rig.start();
        rig.run(100);
        assert_eq!(rig.sent(Sent::Down), 1);
        rig.pad.refuses = Some(|event| event == Sent::Up);
        rig.stop(StopReason::User);
        assert_eq!(rig.phase(), Phase::Off);
        assert!(rig.machine.is_mouse_down());
        assert!(rig.machine.release_mouse(rig.now, &mut rig.pad).is_err());
        assert!(rig.machine.is_mouse_down());
        rig.pad.refuses = None;
        assert!(rig.machine.release_mouse(rig.now, &mut rig.pad).is_ok());
        assert!(!rig.machine.is_mouse_down());
        assert_eq!(rig.last(), Some(Sent::Up));
    }

    #[test]
    fn a_reel_that_drops_out_restarts_the_wait_for_bars() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.hook();
        rig.world.reel = Ok(reel_without_bars());
        rig.run(2_000);
        rig.world.reel = Ok(no_reel());
        rig.run(50);
        rig.world.reel = Ok(reel_without_bars());
        let events = rig.run(2_000);
        assert_eq!(reel_ended(&events), None);
        assert_eq!(rig.phase(), Phase::Fishing);
        let events = rig.run(1_100);
        assert!(reel_ended(&events).is_some());
    }

    #[test]
    fn ui_navigation_is_switched_on_once_per_roblox_process() {
        let mut rig = Rig::new();
        rig.start();
        rig.run(100);
        assert_eq!(rig.sent(Sent::Tap(Key::Backslash)), 1);
        rig.stop(StopReason::User);
        rig.machine.set_config(Config::precise());
        rig.machine.set_controller(rig.stub());
        rig.start();
        rig.run(100);
        assert_eq!(rig.sent(Sent::Tap(Key::Backslash)), 1);
        rig.stop(StopReason::Disconnected);
        rig.machine.forget_ui_navigation();
        rig.start();
        rig.run(100);
        assert_eq!(rig.sent(Sent::Tap(Key::Backslash)), 2);
    }

    #[test]
    fn a_faulting_power_read_never_presses_the_button() {
        let mut rig = Rig::new();
        rig.world.power = Err(ReadFault::Unreadable("the power bar"));
        rig.start();
        rig.run(400);
        assert_eq!(rig.sent(Sent::Down), 0);
        assert_eq!(rig.phase(), Phase::Casting);
        rig.world.power = Ok(None);
        rig.step();
        assert_eq!(rig.sent(Sent::Down), 1);
    }

    #[test]
    fn a_reel_without_bars_ends_only_after_three_seconds() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.hook();
        rig.decision.set(ReelDecision::Hold);
        rig.step();
        assert_eq!(rig.last(), Some(Sent::Down));
        let mark = rig.mark();
        rig.world.reel = Ok(reel_without_bars());
        let events = rig.run(2000);
        assert!(reel_ended(&events).is_none());
        assert_eq!(rig.phase(), Phase::Fishing);
        assert_eq!(rig.since(mark), [Sent::Up]);
        rig.world.reel = Ok(reel_at(10.0));
        rig.step();
        assert_eq!(rig.last(), Some(Sent::Down));
        rig.world.reel = Ok(reel_without_bars());
        let events = rig.run(2990);
        assert!(reel_ended(&events).is_none());
        let events = rig.run(20);
        assert!(matches!(reel_ended(&events), Some(MacroEvent::ReelEnded { success: false, .. })));
    }

    #[test]
    fn a_cursor_outside_the_game_is_moved_to_its_centre_before_the_cast() {
        let mut rig = Rig::with(click_config());
        rig.screen.cursor = Some(ScreenPoint { x: 0, y: 0 });
        rig.start();
        rig.step();
        assert_eq!(rig.pad.sent, [Sent::Move(600, 300), Sent::Down]);
    }

    #[test]
    fn a_cursor_on_a_window_over_the_game_is_moved_to_where_the_game_shows() {
        let mut rig = Rig::with(click_config());
        rig.screen.cursor = Some(ScreenPoint { x: 300, y: 100 });
        rig.screen.covered_left_of = Some(700);
        rig.start();
        rig.step();
        assert_eq!(rig.pad.sent, [Sent::Move(850, 300), Sent::Down], "the centre is covered too, so the spot right of it");
    }

    #[test]
    fn the_cast_is_released_at_the_threshold_and_not_before() {
        let mut rig = Rig::new();
        rig.world.power = Ok(Some(27.9));
        rig.start();
        rig.run(300);
        assert_eq!(rig.phase(), Phase::Casting);
        assert_eq!(rig.sent(Sent::Up), 0);
        assert_eq!(rig.machine.status().power, Some(27.9));
        rig.world.power = Ok(Some(28.0));
        let events = rig.step();
        assert!(events.contains(&MacroEvent::CastReleased { power: 28.0 }));
        assert_eq!(rig.phase(), Phase::Casted);
        assert_eq!(rig.last(), Some(Sent::Up));
    }

    #[test]
    fn the_shake_starts_after_the_post_cast_delay() {
        let mut rig = Rig::new();
        rig.world.power = Ok(Some(50.0));
        rig.start();
        let events = rig.run(55);
        assert!(matches!(events.last(), Some(MacroEvent::CastReleased { .. })));
        rig.world.power = Ok(None);
        let events = rig.run(145);
        assert!(events.is_empty());
        assert_eq!(rig.phase(), Phase::Casted);
        assert_eq!(rig.step(), [MacroEvent::ShakeStarted]);
        assert_eq!(rig.phase(), Phase::Shake);
    }

    #[test]
    fn a_cast_with_no_power_bar_is_cast_again_and_the_rod_key_needs_a_known_missing_rod() {
        let mut rig = Rig::new();
        rig.start();
        let events = rig.run(15_100);
        assert_eq!(count(&events, &MacroEvent::CastTimedOut), 1);
        assert_eq!(count(&events, &MacroEvent::CastStarted), 2);
        assert_eq!(rig.phase(), Phase::Casting);
        assert_eq!(rig.sent(Sent::Tap(Key::Digit1)), 0);
        rig.world.rod = Some(false);
        rig.run(15_300);
        // Once after the timeout, and once before the next cast finds another item still in the hand.
        assert_eq!(rig.sent(Sent::Tap(Key::Digit1)), 2);
        assert_eq!(rig.last(), Some(Sent::Down));
        assert!(rig.world.forgets >= 3);
    }

    #[test]
    fn a_cast_timeout_stops_the_macro_when_recast_is_off() {
        let mut rig = Rig::with(Config { cast_on_timeout: false, ..Config::dynamic() });
        rig.start();
        let events = rig.run(15_100);
        assert!(events.contains(&MacroEvent::Stopped(StopReason::CastTimeout)));
        assert_eq!(rig.phase(), Phase::Off);
        assert_eq!(rig.machine.status().stop_reason.as_deref(), Some("Cast timed out"));
        assert_eq!(rig.last(), Some(Sent::Up));
        assert_eq!(rig.sent(Sent::Tap(Key::Digit1)), 0);
    }

    #[test]
    fn a_shake_with_nothing_on_screen_times_out_into_a_new_cast() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        let events = rig.run(15_000);
        assert!(events.contains(&MacroEvent::CastTimedOut));
        assert_eq!(rig.phase(), Phase::Casting);
        assert_eq!(rig.sent(Sent::Tap(Key::Enter)), 0);
    }

    #[test]
    fn a_reel_without_a_shake_button_is_timed_from_the_start_of_the_shake_phase() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.run(700);
        rig.hook();
        rig.world.reel = Ok(no_reel());
        let events = rig.run(200);
        let Some(MacroEvent::ReelEnded { shake: Some(shake), .. }) = reel_ended(&events) else {
            panic!("no reel end with a shake timing in {events:?}");
        };
        assert_eq!(shake.mode, None);
        assert!(shake.duration >= Duration::from_millis(700));
        assert_eq!(shake.to_record().mode, NO_SHAKE_LABEL);
        assert_eq!(rig.sent(Sent::Tap(Key::Enter)), 0);
    }

    #[test]
    fn a_full_cycle_in_enter_mode() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        let mark = rig.mark();
        rig.run(100);
        assert!(rig.since(mark).is_empty());
        rig.world.button = Ok(Some(button(400.0, 200.0, 100.0)));
        rig.run(500);
        let shaking = rig.since(mark);
        assert_eq!(shaking.iter().filter(|sent| **sent == Sent::Tap(Key::Enter)).count(), 20);
        assert!(shaking.iter().all(|sent| matches!(sent, Sent::Tap(Key::Enter) | Sent::Up)));
        assert!(rig.hook().contains(&MacroEvent::ReelStarted));
        rig.decision.set(ReelDecision::Hold);
        rig.run(50);
        assert_eq!(rig.last(), Some(Sent::Down));
        assert_eq!(rig.machine.status().progress, Some(10.0));
        rig.world.reel = Ok(reel_at(99.8));
        rig.step();
        assert_eq!(rig.last(), Some(Sent::Up));
        let mark = rig.mark();
        rig.run(300);
        assert!(rig.since(mark).is_empty());
        rig.world.reel = Ok(no_reel());
        let events = rig.run(95);
        assert!(reel_ended(&events).is_none());
        let events = rig.run(10);
        let shake = ShakeTiming { mode: Some(ShakeMode::Enter), duration: Duration::from_millis(500) };
        let ended = MacroEvent::ReelEnded { success: true, duration: Duration::from_millis(360), shake: Some(shake) };
        assert_eq!(reel_ended(&events), Some(&ended));
        let mut stats = SessionStats::default();
        stats.record(&CatchRecord {
            timestamp: String::new(),
            fish: FishInfo::default(),
            duration: Duration::from_millis(360),
            success: true,
            config: "Dynamic".into(),
            rod: None,
            shake: Some(shake.to_record()),
        });
        assert_eq!(stats.caught(), 1);
        assert_eq!(stats.shake_average("Enter"), Some(Duration::from_millis(500)));
        assert!(rig.run(20).contains(&MacroEvent::CastStarted));
    }

    #[test]
    fn a_full_cycle_in_click_mode() {
        let mut rig = Rig::with(click_config());
        rig.cast_to_shake();
        rig.world.button = Ok(Some(button(400.0, 200.0, 100.0)));
        let mark = rig.mark();
        rig.step();
        assert_eq!(rig.since(mark), [Sent::Move(550, 300), Sent::Down]);
        let mark = rig.mark();
        rig.run(20);
        assert_eq!(rig.since(mark), [Sent::Up]);
        rig.world.button = Ok(Some(button(181.5, 81.5, 37.0)));
        let mark = rig.mark();
        rig.step();
        assert_eq!(rig.since(mark), [Sent::Move(300, 150), Sent::Down]);
        rig.run(170);
        rig.world.reel = Ok(reel_at(99.9));
        rig.step();
        assert_eq!(rig.phase(), Phase::Fishing);
        assert_eq!(rig.last(), Some(Sent::Up));
        rig.step();
        rig.world.reel = Ok(no_reel());
        let events = rig.run(105);
        let Some(MacroEvent::ReelEnded { success: true, shake: Some(shake), .. }) = reel_ended(&events) else {
            panic!("no won reel end in {events:?}");
        };
        assert_eq!(*shake, ShakeTiming { mode: Some(ShakeMode::Click), duration: Duration::from_millis(200) });
        assert_eq!(shake.to_record().mode, "Click");
        assert_eq!(rig.sent(Sent::Tap(Key::Enter)), 0);
        assert_eq!(rig.sent(Sent::Tap(Key::Backslash)), 0);
    }

    #[test]
    fn a_reel_that_disappears_early_is_a_lost_catch() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.hook();
        rig.run(200);
        rig.world.reel = Ok(no_reel());
        let events = rig.run(105);
        let Some(MacroEvent::ReelEnded { success: false, duration, shake: Some(shake) }) = events.last() else {
            panic!("no lost reel end at the end of {events:?}");
        };
        assert_eq!(*duration, Duration::from_millis(205));
        assert_eq!(shake.mode, None);
        assert_eq!(rig.phase(), Phase::Done);
    }

    #[test]
    fn the_reel_follows_the_controller_and_shows_its_view() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.hook();
        let mark = rig.mark();
        rig.decision.set(ReelDecision::Hold);
        rig.run(20);
        rig.decision.set(ReelDecision::Release);
        rig.run(20);
        assert_eq!(rig.since(mark), [Sent::Down, Sent::Up]);
        let view = ReelView { fish: 0.4, bar_center: 0.5, bar_width: 0.3, destination: 0.7 };
        assert_eq!(rig.machine.status().reel, Some(view));
    }

    /// A rig in the reel with the button held down.
    fn held_reel() -> Rig {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.hook();
        rig.decision.set(ReelDecision::Hold);
        rig.step();
        assert_eq!(rig.last(), Some(Sent::Down));
        rig
    }

    #[test]
    fn given_a_short_bar_read_miss_when_the_bars_come_back_then_the_controller_keeps_what_it_learned() {
        let mut rig = held_reel();
        let resets = rig.resets.get();
        let good = rig.world.reel.clone();
        rig.world.reel = Ok(reel_without_bars());
        rig.run(200);
        assert_eq!(rig.last(), Some(Sent::Up), "it lets go while the bars can't be read");
        rig.world.reel = good;
        rig.run(100);
        assert_eq!(rig.resets.get(), resets);
        assert_eq!(rig.last(), Some(Sent::Down));
    }

    #[test]
    fn losing_focus_in_a_reel_pauses_once_and_the_reel_is_picked_up_again() {
        let mut rig = held_reel();
        let mark = rig.mark();
        rig.screen.in_front = false;
        rig.world.button = Ok(Some(button(400.0, 200.0, 100.0)));
        let events = rig.run(1000);
        assert_eq!(events, [MacroEvent::Paused]);
        assert_eq!(rig.since(mark), [Sent::Up]);
        assert!(rig.machine.status().paused);
        rig.screen.in_front = true;
        assert!(rig.step().contains(&MacroEvent::Resumed));
        assert_eq!(rig.phase(), Phase::Fishing);
    }

    #[test]
    fn regaining_focus_outside_a_reel_starts_a_new_cast() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.screen.in_front = false;
        rig.run(50);
        rig.screen.in_front = true;
        assert_eq!(rig.step(), [MacroEvent::Resumed, MacroEvent::CastStarted]);
        assert_eq!(rig.phase(), Phase::Casting);
    }

    #[test]
    fn nothing_is_pressed_while_roblox_is_in_the_background() {
        let mut rig = Rig::new();
        rig.screen.in_front = false;
        rig.start();
        let events = rig.run(500);
        assert_eq!(events, [MacroEvent::Paused]);
        assert!(rig.pad.sent.iter().all(|sent| *sent == Sent::Up));
    }

    #[test]
    fn one_faulting_reel_read_lets_go_and_the_next_good_read_holds_again() {
        let mut rig = held_reel();
        rig.world.reel = Err(ReadFault::Unreadable("the reel GUI"));
        assert!(rig.step().is_empty());
        assert_eq!(rig.last(), Some(Sent::Up));
        rig.world.reel = Ok(reel_at(10.0));
        rig.run(20);
        assert_eq!(rig.phase(), Phase::Fishing);
        assert_eq!(rig.last(), Some(Sent::Down));
    }

    #[test]
    fn faults_for_longer_than_the_limit_stop_the_macro_with_the_reason() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        rig.world.session = Err(ReadFault::NotInFisch);
        assert!(rig.run(520).is_empty());
        assert_eq!(rig.phase(), Phase::Shake);
        let events = rig.run(10);
        assert_eq!(events, [MacroEvent::Stopped(StopReason::Fault("you're not in Fisch".into()))]);
        assert_eq!(rig.phase(), Phase::Off);
        assert_eq!(rig.machine.status().stop_reason.as_deref(), Some("Stopped: you're not in Fisch"));
        rig.world.session = Ok(());
        rig.start();
        assert_eq!(rig.machine.status().stop_reason, None);
    }

    #[test]
    fn fault_time_does_not_add_up_across_clean_ticks() {
        let mut rig = Rig::new();
        rig.cast_to_shake();
        for _ in 0..5 {
            rig.world.session = Err(ReadFault::NotInFisch);
            rig.run(400);
            rig.world.session = Ok(());
            rig.step();
        }
        assert_eq!(rig.phase(), Phase::Shake);
    }

    #[test]
    fn garbage_reads_never_press_anything() {
        let mut rig = Rig::with(click_config());
        rig.cast_to_shake();
        let mark = rig.mark();
        let good = button(400.0, 200.0, 100.0);
        let garbage = [
            Ok(Some(button(f32::NAN, 200.0, 100.0))),
            Ok(Some(button(5000.0, 200.0, 100.0))),
            Ok(Some(ShakeButton { viewport: (0.0, 0.0), ..good })),
            Err(ReadFault::Unreadable("the shake button")),
        ];
        for reading in garbage {
            rig.world.button = reading;
            rig.run(100);
        }
        rig.world.button = Ok(Some(good));
        rig.world.reel = Err(ReadFault::Unreadable("the reel GUI"));
        rig.run(100);
        assert_eq!(rig.phase(), Phase::Shake);
        rig.world.button = Ok(None);
        rig.hook();
        rig.decision.set(ReelDecision::Hold);
        let bad_bars = ReelBars { bar_center: f32::NAN, ..bars() };
        rig.world.reel = Ok(ReelState { gui_visible: true, bars: Some(bad_bars), progress_percent: Some(10.0) });
        rig.run(100);
        rig.world.reel = Ok(reel_at(f32::INFINITY));
        rig.run(100);
        assert!(rig.since(mark).iter().all(|sent| *sent == Sent::Up));
    }

    #[test]
    fn a_garbage_cast_power_keeps_the_phase_and_presses_no_key() {
        let mut rig = Rig::new();
        rig.start();
        rig.run(60);
        assert_eq!(rig.last(), Some(Sent::Down));
        rig.world.power = Ok(Some(f32::NAN));
        rig.run(100);
        rig.world.power = Ok(Some(5000.0));
        rig.run(100);
        assert_eq!(rig.phase(), Phase::Casting);
        assert_eq!(rig.sent(Sent::Tap(Key::Enter)), 0);
    }

    #[test]
    fn a_click_shake_without_a_client_area_sends_nothing() {
        let mut rig = Rig::with(click_config());
        rig.cast_to_shake();
        rig.screen.client = None;
        rig.world.button = Ok(Some(button(400.0, 200.0, 100.0)));
        let mark = rig.mark();
        rig.run(200);
        assert!(rig.since(mark).is_empty());
        assert_eq!(rig.phase(), Phase::Shake);
    }

    #[test]
    fn the_watchdog_lets_go_of_a_button_held_for_twenty_seconds() {
        let mut rig = held_reel();
        let mark = rig.mark();
        rig.run(19_900);
        assert!(rig.since(mark).is_empty());
        rig.run(120);
        assert_eq!(rig.since(mark).first(), Some(&Sent::Up));
    }

    #[test]
    fn stop_always_releases_and_reports_only_a_running_macro() {
        let mut rig = Rig::new();
        rig.start();
        rig.run(100);
        assert_eq!(rig.last(), Some(Sent::Down));
        let resets = rig.resets.get();
        assert_eq!(rig.stop(StopReason::User), [MacroEvent::Stopped(StopReason::User)]);
        assert_eq!(rig.last(), Some(Sent::Up));
        assert!(rig.resets.get() > resets);
        assert_eq!(rig.machine.status().stop_reason.as_deref(), Some("Stopped by you"));
        let mark = rig.mark();
        assert!(rig.stop(StopReason::Disconnected).is_empty());
        assert_eq!(rig.since(mark), [Sent::Up]);
        assert_eq!(rig.machine.status().stop_reason.as_deref(), Some("Stopped by you"));
        let mark = rig.mark();
        rig.run(100);
        assert!(rig.since(mark).is_empty());
    }

    #[test]
    fn a_start_with_the_reel_already_up_steers_it_without_a_cast_hold() {
        let mut rig = Rig::new();
        rig.world.reel = Ok(reel_at(10.0));
        rig.start();
        let events = rig.run(10);
        assert_eq!(rig.phase(), Phase::Fishing);
        assert!(events.contains(&MacroEvent::ReelStarted));
        assert!(!events.contains(&MacroEvent::CastStarted));
        assert_eq!(rig.sent(Sent::Down), 0, "no cast hold: {:?}", rig.pad.sent);
        assert!(!rig.machine.is_taken_over(), "a normal run that casts again after the catch");
        rig.decision.set(ReelDecision::Hold);
        rig.run(100);
        assert!(rig.sent(Sent::Down) >= 1, "the reel is steered");
        rig.world.reel = Ok(no_reel());
        let events = rig.run(3_000);
        assert!(reel_ended(&events).is_some());
        assert!(events.contains(&MacroEvent::CastStarted), "the run casts the next one: {events:?}");
    }

    #[test]
    fn a_start_with_the_shake_already_up_shakes_without_a_cast_hold() {
        let mut rig = Rig::new();
        rig.world.button = Ok(Some(button(400.0, 300.0, 50.0)));
        rig.start();
        let events = rig.run(500);
        assert_eq!(rig.phase(), Phase::Shake);
        assert!(!events.contains(&MacroEvent::CastStarted));
        assert_eq!(rig.sent(Sent::Down), 0);
        assert!(rig.sent(Sent::Tap(Key::Enter)) >= 1, "the shake is pressed");
        rig.world.button = Ok(None);
        rig.hook();
    }

    #[test]
    fn a_reel_seen_on_one_tick_only_at_start_does_not_stop_the_cast() {
        let mut rig = Rig::new();
        rig.world.reel = Ok(reel_at(10.0));
        rig.start();
        rig.step();
        assert!(rig.pad.sent.is_empty());
        rig.world.reel = Ok(no_reel());
        let events = rig.run(100);
        assert_eq!(rig.phase(), Phase::Casting);
        assert!(events.contains(&MacroEvent::CastStarted));
        assert_eq!(rig.sent(Sent::Down), 1);
    }

    #[test]
    fn a_start_takes_over_only_on_its_first_look() {
        let mut rig = Rig::new();
        rig.start();
        rig.run(100);
        rig.world.reel = Ok(reel_at(10.0));
        rig.run(100);
        assert_eq!(rig.phase(), Phase::Casting, "a reel mid-cast is the casting phase's business, not a take-over");
    }

    fn caught(events: &[MacroEvent]) -> usize {
        events.iter().filter(|event| matches!(event, MacroEvent::ReelEnded { success: true, .. })).count()
    }

    #[test]
    fn start_on_a_reel_already_won_presses_nothing_and_waits_for_the_close() {
        let mut rig = Rig::new();
        rig.world.reel = Ok(reel_at(99.8));
        rig.start();
        let mut events = rig.run(100);
        assert_eq!(rig.phase(), Phase::Fishing);
        assert_eq!(rig.sent(Sent::Down), 0, "a won reel is not pressed: {:?}", rig.pad.sent);
        rig.world.reel = Ok(no_reel());
        events.extend(rig.run(200));
        assert_eq!(caught(&events), 1, "it ends as caught: {events:?}");
    }

    #[test]
    fn rod_start_mid_reel_takes_over_and_keeps_farming() {
        let mut rig = Rig::new();
        rig.world.reel = Ok(reel_at(40.0));
        rig.start();
        let mut events = rig.run(200);
        assert_eq!(rig.phase(), Phase::Fishing);
        rig.world.reel = Ok(reel_at(99.9));
        events.extend(rig.run(50));
        rig.world.reel = Ok(no_reel());
        events.extend(rig.run(500));
        assert_eq!(caught(&events), 1, "{events:?}");
        assert!(!rig.machine.is_taken_over());
        assert_ne!(rig.phase(), Phase::Off, "the macro keeps running");
        assert_eq!(rig.phase(), Phase::Casting, "back to casting the next one");
        assert!(events.contains(&MacroEvent::CastStarted));
    }

    #[test]
    fn a_start_during_a_shake_shakes_then_reels_then_casts_the_next() {
        let mut rig = Rig::new();
        rig.world.button = Ok(Some(button(400.0, 300.0, 50.0)));
        rig.start();
        let mut events = rig.run(300);
        assert_eq!(rig.phase(), Phase::Shake);
        assert!(rig.sent(Sent::Tap(Key::Enter)) >= 1, "the shake is pressed");
        rig.world.button = Ok(None);
        events.extend(rig.hook());
        rig.world.reel = Ok(reel_at(99.9));
        events.extend(rig.run(50));
        rig.world.reel = Ok(no_reel());
        events.extend(rig.run(500));
        assert_eq!(caught(&events), 1, "{events:?}");
        assert!(events.contains(&MacroEvent::CastStarted), "the next cast: {events:?}");
    }

    #[test]
    fn a_start_with_a_read_error_looks_again_before_casting() {
        let mut rig = Rig::new();
        rig.world.reel = Err(ReadFault::Unreadable("reel"));
        rig.start();
        rig.step();
        assert_eq!(rig.sent(Sent::Down), 0, "no cast on a failed look: {:?}", rig.pad.sent);
        rig.world.reel = Ok(reel_at(10.0));
        rig.run(100);
        assert_eq!(rig.phase(), Phase::Fishing, "the reel seen after the error is taken over");
        assert_eq!(rig.sent(Sent::Down), 0, "no cast hold: {:?}", rig.pad.sent);
    }

    #[test]
    fn a_reel_that_closes_high_short_of_the_threshold_was_caught() {
        for (progress, caught) in [(85.1, true), (99.1, true), (2.0, false), (0.0, false)] {
            let mut rig = Rig::new();
            rig.cast_to_shake();
            rig.hook();
            rig.world.reel = Ok(reel_at(progress));
            rig.run(100);
            rig.world.reel = Ok(no_reel());
            let events = rig.run(200);
            let Some(MacroEvent::ReelEnded { success, .. }) = reel_ended(&events) else {
                panic!("{progress} %: no reel end in {events:?}");
            };
            assert_eq!(*success, caught, "closed at {progress} %");
        }
    }
}
