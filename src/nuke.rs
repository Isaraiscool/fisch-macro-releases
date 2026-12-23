// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code, written for the Nuke minigame. Not from any earlier build.

//! The Nuke minigame, "Balance The Nuke!": a needle swings on a gauge for about ten seconds and has to be kept
//! in the green middle by pressing Q and E. The balancer presses the key that brings the needle back toward 0,
//! several times in a row when it is far out.
//!
//! The needle as measured live (2 ms reads of the Rotation with the key state): between presses it runs away
//! from 0 at about 100 degrees a second toward the side it leans; every press (the key going down) makes it jump
//! about 14.2 degrees the key's way at once, a few game frames later. Holding the key adds nothing. A press
//! while the needle is within one jump of 0 throws it across to the other side, where it runs away the other
//! way, so the balancer presses only once the needle is at least a jump out, counting the jumps still on their
//! way.

use std::time::{Duration, Instant};

use crate::input::{InputSink, Key};

/// Which key moves the needle which way. Q is the left button under the gauge and throws the needle left (the
/// angle down), E the right one and throws it right. Measured live; swap the two here if the game changes.
pub const LOWER_KEY: Key = Key::Q;
pub const RAISE_KEY: Key = Key::E;
/// How far one press throws the needle, in degrees (14.04 to 14.33 measured, a little less late in the round).
pub const JUMP_DEG: f32 = 14.2;
/// How fast the needle runs away from 0 between presses, in degrees a second (92 to 108 measured, about the
/// same at every angle).
/// Kept with the other measurements; only the tests' needle runs on it.
#[cfg_attr(not(test), allow(dead_code))]
pub const DRIFT_DEG_S: f32 = 100.0;
/// Nothing is pressed while the needle, with the jumps still on their way, is closer to 0 than this: a press
/// would throw it across. About one jump.
pub const TAP_AT_DEG: f32 = 14.0;
/// The shortest time from one press to the next, so Roblox sees each one: at most 20 presses a second.
pub const MIN_TAP_GAP: Duration = Duration::from_millis(50);
/// How long a key stays down for one press, like a person's tap. Only the key going down counts.
pub const KEY_HOLD: Duration = Duration::from_millis(20);
/// A press whose jump has not shown after this long is taken as lost.
const JUMP_WAIT: Duration = Duration::from_millis(150);
/// A change between two reads of at least this part of a jump, the press's way, is that press landing.
const JUMP_SEEN_PART: f32 = 0.6;
/// The minigame counts as over only after it has been gone this long, so one missed read does not end it.
pub const END_GRACE: Duration = Duration::from_millis(250);

/// How long after the gauge left the screen the result is still looked for: "Challenge completed!" or the
/// Success or Fail sound may show only once the gauge has slid away.
pub const RESULT_WAIT: Duration = Duration::from_secs(3);
/// The raw end signals go to the deep log from this far into a round (the countdown starts at about 10 s) and
/// while the result is looked for.
const TRACE_FROM: Duration = Duration::from_secs(8);
const TRACE_FROM_SECONDS_LEFT: u8 = 2;
/// "Challenge completed!" counts as showing only when its text is less transparent than this (when the offsets
/// say where TextTransparency is; else Visible alone decides).
const SHOWN_TRANSPARENCY: f32 = 0.9;

/// The needle's angle is trusted only when it is no further out than this.
const ANGLE_LIMIT_DEG: f32 = 90.0;
/// How far the cached sine and cosine may be from the cached angle's.
const TRIG_SLACK: f32 = 0.02;
/// How far the cached angle may lag the Rotation property, in degrees. Seen up to about 1 degree, and a press
/// can fall between the two.
const RENDER_LAG_DEG: f32 = 30.0;

/// The minigame as read from memory, while it is on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NukeState {
    /// The needle's angle in degrees, 0 in the middle. None when the read failed its check: then nothing is
    /// pressed.
    pub angle_deg: Option<f32>,
    /// The big countdown under the gauge, 9 to 0.
    pub seconds_left: Option<u8>,
    /// "Challenge completed!" is showing: the minigame is won.
    pub finished: bool,
}

/// What the game shows about how a round ended, readable whether the gauge is on screen or not. Each part is
/// None when it could not be read (the Sound flag needs the offsets feed's `Sound.IsPlaying`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EndSignals {
    /// `Center.Finished` ("Challenge completed!") has Visible on, wherever Center is.
    pub finished_visible: Option<bool>,
    /// Its TextTransparency, 0 opaque to 1 invisible.
    pub finished_transparency: Option<f32>,
    /// `Center`, the parent of the gauge and the label.
    pub center_visible: Option<bool>,
    /// Center's top edge on screen; it slides below the screen when the round ends.
    pub center_y: Option<f32>,
    /// The NukeMinigame ScreenGui is enabled.
    pub gui_enabled: Option<bool>,
    /// The `Success` and `Fail` Sounds under the ScreenGui are playing.
    pub success_playing: Option<bool>,
    pub fail_playing: Option<bool>,
}

/// Reads the Nuke minigame.
pub trait NukeGame {
    /// None while it is not on screen.
    fn nuke_minigame(&mut self) -> Option<NukeState>;
    /// None when the minigame's parts are not found.
    fn nuke_signals(&mut self) -> Option<EndSignals>;
}

/// What showed how a round ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    /// "Challenge completed!" showed: won.
    FinishedLabel,
    /// The Success sound started: won.
    SuccessSound,
    /// The Fail sound started: lost.
    FailSound,
}

impl Evidence {
    pub fn won(self) -> bool {
        self != Evidence::FailSound
    }

    pub fn describe(self) -> &'static str {
        match self {
            Evidence::FinishedLabel => "\"Challenge completed!\" showed",
            Evidence::SuccessSound => "the Success sound played",
            Evidence::FailSound => "the Fail sound played",
        }
    }
}

/// How a round ended, as far as the macro can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Shown by `evidence`, `after_gauge` after the gauge left the screen (None: while it was still up).
    Shown { evidence: Evidence, after_gauge: Option<Duration> },
    /// Not shown yet: it is looked for during `RESULT_WAIT` and a `Result` event follows.
    Awaited,
    /// Nothing readable showed it. Never counted as lost.
    Unknown,
}

impl Verdict {
    /// The log's words for it.
    pub fn describe(self) -> String {
        match self {
            Verdict::Shown { evidence, after_gauge } => {
                let outcome = if evidence.won() { "won" } else { "lost" };
                let when = after_gauge.map_or_else(|| "while the gauge was up".to_string(), |after| format!("{:.1} s after the gauge left", after.as_secs_f64()));
                format!("{outcome} ({} {when})", evidence.describe())
            }
            Verdict::Awaited => "result not shown yet, still looking".into(),
            Verdict::Unknown => format!("result unknown (no \"Challenge completed!\", Success or Fail sound read within {} s)", RESULT_WAIT.as_secs()),
        }
    }
}

/// Watches the end signals for one round. A sound counts only once it was read quiet first in the round, so a
/// sound still playing from before, or a flag at an offset that moved, is no result.
#[derive(Debug, Default, Clone, Copy)]
struct ResultWatch {
    success_quiet: bool,
    fail_quiet: bool,
}

impl ResultWatch {
    fn see(&mut self, signals: Option<EndSignals>) -> Option<Evidence> {
        let signals = signals?;
        let shown = signals.finished_visible == Some(true) && signals.finished_transparency.is_none_or(|clear| clear < SHOWN_TRANSPARENCY);
        let success = self.success_quiet && signals.success_playing == Some(true);
        let fail = self.fail_quiet && signals.fail_playing == Some(true);
        self.success_quiet |= signals.success_playing == Some(false);
        self.fail_quiet |= signals.fail_playing == Some(false);
        if shown {
            Some(Evidence::FinishedLabel)
        } else if success && !fail {
            Some(Evidence::SuccessSound)
        } else if fail && !success {
            Some(Evidence::FailSound)
        } else {
            None
        }
    }
}

/// A round whose gauge has left the screen and whose result is still looked for.
struct Afterwards {
    gone_at: Instant,
    watch: ResultWatch,
}

/// Sends the raw end signals to the deep log.
fn trace_signals(when: &str, signals: Option<EndSignals>) {
    if log::log_enabled!(target: crate::applog::TRACE_TARGET, log::Level::Debug) {
        match signals {
            Some(signals) => log::debug!(target: crate::applog::TRACE_TARGET, "Nuke signals ({when}): {signals:?}"),
            None => log::debug!(target: crate::applog::TRACE_TARGET, "Nuke signals ({when}): the minigame's parts are not found"),
        }
    }
}

/// The needle's angle from the Pointer's Rotation and its render cache (angle, sine, cosine). Both sit at raw
/// offsets that a Roblox update may move, so the angle is trusted only when the cache agrees with itself and
/// with the Rotation, and the angle is a sane one.
pub fn checked_angle(rotation: f32, cache: [f32; 3]) -> Option<f32> {
    let [angle, sin, cos] = cache;
    let finite = [rotation, angle, sin, cos].iter().all(|value| value.is_finite());
    if !finite || rotation.abs() > ANGLE_LIMIT_DEG || angle.abs() > ANGLE_LIMIT_DEG {
        return None;
    }
    let radians = angle.to_radians();
    let trig_agrees = (sin - radians.sin()).abs() <= TRIG_SLACK && (cos - radians.cos()).abs() <= TRIG_SLACK;
    (trig_agrees && (rotation - angle).abs() <= RENDER_LAG_DEG).then_some(rotation)
}

/// The key that brings a needle at `predicted` degrees back toward 0.
pub fn key_for(predicted: f32) -> Key {
    if predicted > 0.0 { LOWER_KEY } else { RAISE_KEY }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The minigame came on screen.
    Started,
    /// The angle read failed its check. Sent once a minigame; nothing is pressed while it fails.
    BadAngle,
    /// The minigame left the screen. `verdict` is `Awaited` when the result has not shown yet: a `Result`
    /// follows within `RESULT_WAIT`.
    Ended { taps: u32, duration: Duration, verdict: Verdict },
    /// The result of the round that ended `Awaited`: `Shown` or `Unknown`.
    Result { verdict: Verdict },
}

/// One minigame, from when it came on screen.
struct Round {
    started: Instant,
    taps: u32,
    /// The result, once it showed.
    shown: Option<Verdict>,
    watch: ResultWatch,
    bad_angle_told: bool,
    /// The last angle read, to see jumps land.
    last_angle: Option<f32>,
    /// The last press.
    last_tap: Option<Instant>,
    /// Presses whose jump has not shown yet: when, and the way it throws the needle (-1 or +1).
    on_the_way: Vec<(Instant, f32)>,
    /// Since when the minigame has been gone.
    gone_since: Option<Instant>,
}

impl Round {
    fn new(now: Instant) -> Self {
        Round { started: now, taps: 0, shown: None, watch: ResultWatch::default(), bad_angle_told: false, last_angle: None, last_tap: None, on_the_way: Vec::new(), gone_since: None }
    }

    /// Whether the raw end signals go to the deep log this tick: in the round's last seconds.
    fn tracing(&self, now: Instant, seconds_left: Option<u8>) -> bool {
        now.saturating_duration_since(self.started) >= TRACE_FROM || seconds_left.is_some_and(|left| left <= TRACE_FROM_SECONDS_LEFT)
    }

    /// Crosses off the presses whose jump showed between the last read and this one, and those given up on.
    fn see_jumps(&mut self, now: Instant, angle: f32) {
        self.on_the_way.retain(|&(at, _)| now.saturating_duration_since(at) < JUMP_WAIT);
        let Some(last) = self.last_angle.replace(angle) else { return };
        let Some(&(_, way)) = self.on_the_way.first() else { return };
        let jumps = ((angle - last) * way / JUMP_DEG + (1.0 - JUMP_SEEN_PART)).floor().max(0.0) as usize;
        let landed = jumps.min(self.on_the_way.iter().take_while(|&&(_, other)| other == way).count());
        self.on_the_way.drain(..landed);
    }

    /// Where the needle ends up once the jumps on their way have landed, not counting its run meanwhile.
    fn after_jumps(&self, angle: f32) -> f32 {
        angle + self.on_the_way.iter().map(|&(_, way)| way * JUMP_DEG).sum::<f32>()
    }
}

/// Keeps the needle in the green. Fed one read a tick by the worker.
#[derive(Default)]
pub struct Balancer {
    round: Option<Round>,
    /// The round that ended without a result yet.
    afterwards: Option<Afterwards>,
    /// The result of the last round, once known.
    last_result: Option<Verdict>,
    /// A key that is down, and since when. It goes up after `KEY_HOLD`, or at once when the press must end.
    held: Option<(Key, Instant)>,
}

impl Balancer {
    /// A minigame is on screen (or was a moment ago).
    pub fn is_active(&self) -> bool {
        self.round.is_some()
    }

    /// The result of a round that ended is still looked for: the end signals are wanted every tick.
    pub fn wants_signals(&self) -> bool {
        self.round.is_some() || self.afterwards.is_some()
    }

    /// How the last round ended, once known (`Shown` or `Unknown`). Only the tests ask for now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn last_result(&self) -> Option<Verdict> {
        self.last_result
    }

    /// Presses sent in the minigame under way.
    pub fn taps(&self) -> u32 {
        self.round.as_ref().map_or(0, |round| round.taps)
    }

    /// Lets a held key go. Tried again on the next call when Windows refuses.
    pub fn release(&mut self, input: &mut dyn InputSink) {
        if let Some((key, _)) = self.held {
            match input.key_up(key) {
                Ok(()) => self.held = None,
                Err(error) => log::warn!("Nuke: letting {key:?} go was refused ({error})"),
            }
        }
    }

    /// Ends the minigame under way, or the look for its result, without waiting, as when the setting is turned
    /// off or Roblox is gone. A held key goes up. A result not shown by then is unknown.
    pub fn cancel(&mut self, now: Instant, input: &mut dyn InputSink) -> Option<Event> {
        self.release(input);
        if self.afterwards.take().is_some() {
            return Some(self.decided(Verdict::Unknown));
        }
        let round = self.round.take()?;
        let verdict = round.shown.unwrap_or(Verdict::Unknown);
        self.last_result = Some(verdict);
        Some(Event::Ended { taps: round.taps, duration: now.saturating_duration_since(round.started), verdict })
    }

    fn decided(&mut self, verdict: Verdict) -> Event {
        self.last_result = Some(verdict);
        Event::Result { verdict }
    }

    /// The gauge has been gone for the grace: the round ends, and its result is looked for a while more when it
    /// has not shown yet.
    fn end_round(&mut self, gone_at: Instant) -> Option<Event> {
        let round = self.round.take()?;
        let duration = gone_at.saturating_duration_since(round.started);
        let verdict = match round.shown {
            Some(shown) => {
                self.last_result = Some(shown);
                shown
            }
            None => {
                self.afterwards = Some(Afterwards { gone_at, watch: round.watch });
                Verdict::Awaited
            }
        };
        Some(Event::Ended { taps: round.taps, duration, verdict })
    }

    /// Looks for the result of the round that ended, until it shows or `RESULT_WAIT` is up.
    fn look_afterwards(&mut self, now: Instant, signals: Option<EndSignals>) -> Option<Event> {
        let afterwards = self.afterwards.as_mut()?;
        trace_signals("after the round", signals);
        let after = now.saturating_duration_since(afterwards.gone_at);
        let verdict = match afterwards.watch.see(signals) {
            Some(evidence) => Verdict::Shown { evidence, after_gauge: Some(after) },
            None if after >= RESULT_WAIT => Verdict::Unknown,
            None => return None,
        };
        self.afterwards = None;
        Some(self.decided(verdict))
    }

    /// One step: `read` is this tick's read, `signals` the end signals (read while `wants_signals`), `in_front`
    /// whether Roblox is the foreground window. Presses at most one key, and only when Roblox is in front and the
    /// angle passed its check.
    pub fn tick(&mut self, now: Instant, read: Option<NukeState>, signals: Option<EndSignals>, in_front: bool, input: &mut dyn InputSink) -> Vec<Event> {
        let mut events = Vec::new();
        let press_over = self.held.is_some_and(|(_, since)| now.saturating_duration_since(since) >= KEY_HOLD);
        if press_over || !in_front || read.is_none_or(|state| state.finished) {
            self.release(input);
        }
        let Some(state) = read else {
            if let Some(round) = &mut self.round {
                let since = *round.gone_since.get_or_insert(now);
                trace_signals("gauge gone", signals);
                if round.shown.is_none()
                    && let Some(evidence) = round.watch.see(signals)
                {
                    round.shown = Some(Verdict::Shown { evidence, after_gauge: Some(now.saturating_duration_since(since)) });
                }
                if now.saturating_duration_since(since) >= END_GRACE {
                    events.extend(self.end_round(since));
                }
            } else {
                events.extend(self.look_afterwards(now, signals));
            }
            return events;
        };
        if self.afterwards.take().is_some() {
            // A new round came up before the last one's result showed.
            events.push(self.decided(Verdict::Unknown));
        }
        let round = self.round.get_or_insert_with(|| {
            events.push(Event::Started);
            Round::new(now)
        });
        round.gone_since = None;
        if round.tracing(now, state.seconds_left) {
            trace_signals("last seconds", signals);
        }
        if round.shown.is_none() {
            let evidence = round.watch.see(signals).or(state.finished.then_some(Evidence::FinishedLabel));
            round.shown = evidence.map(|evidence| Verdict::Shown { evidence, after_gauge: None });
        }
        if state.finished {
            return events;
        }
        let Some(angle) = state.angle_deg else {
            round.last_angle = None;
            if !round.bad_angle_told {
                round.bad_angle_told = true;
                events.push(Event::BadAngle);
            }
            return events;
        };
        round.see_jumps(now, angle);
        let landing = round.after_jumps(angle);
        if log::log_enabled!(target: crate::applog::TRACE_TARGET, log::Level::Debug) {
            let seconds = state.seconds_left.map_or_else(|| "?".to_string(), |seconds| seconds.to_string());
            log::debug!(
                target: crate::applog::TRACE_TARGET,
                "Nuke tick: angle {angle:.2}, {} jumps on the way, lands at {landing:.2}, {seconds} s left",
                round.on_the_way.len()
            );
        }
        let too_soon = round.last_tap.is_some_and(|at| now.saturating_duration_since(at) < MIN_TAP_GAP);
        if !in_front || self.held.is_some() || too_soon || landing.abs() < TAP_AT_DEG {
            return events;
        }
        let key = key_for(landing);
        if let Err(error) = input.key_down(key) {
            log::warn!("Nuke: the {key:?} press was refused ({error})");
            return events;
        }
        self.held = Some((key, now));
        round.taps += 1;
        round.last_tap = Some(now);
        round.on_the_way.push((now, if key == LOWER_KEY { -1.0 } else { 1.0 }));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::ScreenPoint;
    use crate::input::InputError;

    /// The worker's fast tick.
    const TICK: Duration = Duration::from_nanos(8_333_333);

    /// Records key presses and releases; every other input is a bug.
    #[derive(Default)]
    struct Keys {
        downs: Vec<Key>,
        ups: Vec<Key>,
    }

    impl InputSink for Keys {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            panic!("the balancer never clicks");
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            panic!("the balancer never clicks");
        }

        fn tap_key(&mut self, _key: Key) -> Result<(), InputError> {
            panic!("the balancer holds keys, it does not tap them");
        }

        fn key_down(&mut self, key: Key) -> Result<(), InputError> {
            self.downs.push(key);
            Ok(())
        }

        fn key_up(&mut self, key: Key) -> Result<(), InputError> {
            self.ups.push(key);
            Ok(())
        }

        fn move_cursor(&mut self, _to: ScreenPoint) -> Result<(), InputError> {
            panic!("the balancer never moves the cursor");
        }
    }

    fn at(angle: f32) -> Option<NukeState> {
        Some(NukeState { angle_deg: Some(angle), seconds_left: Some(9), finished: false })
    }

    fn secs(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    /// The needle as measured: it runs away from 0 at `drift` degrees a second toward the side it leans, and a
    /// press makes it jump `jump` degrees the key's way `delay` after the key goes down. Read every tick.
    struct Needle {
        angle: f32,
        drift: f32,
        jump: f32,
        delay: Duration,
        /// Presses on their way: when they land, and which way.
        coming: Vec<(Instant, f32)>,
    }

    impl Needle {
        fn new(angle: f32, delay_ms: u64) -> Self {
            Needle { angle, drift: DRIFT_DEG_S, jump: JUMP_DEG, delay: Duration::from_millis(delay_ms), coming: Vec::new() }
        }

        /// Runs the balancer against the needle for `seconds` and returns the angles it went through.
        fn run(&mut self, balancer: &mut Balancer, keys: &mut Keys, t0: Instant, seconds: f64) -> Vec<f32> {
            let mut angles = Vec::new();
            let ticks = (seconds / TICK.as_secs_f64()) as u32;
            for n in 0..ticks {
                let now = t0 + TICK * n;
                let before = keys.downs.len();
                balancer.tick(now, at(self.angle), None, true, keys);
                for key in &keys.downs[before..] {
                    self.coming.push((now + self.delay, if *key == LOWER_KEY { -self.jump } else { self.jump }));
                }
                let next = now + TICK;
                let landed: f32 = self.coming.iter().filter(|(at, _)| *at <= next).map(|&(_, push)| push).sum();
                self.coming.retain(|(at, _)| *at > next);
                let lean = if self.angle == 0.0 { 1.0 } else { self.angle.signum() };
                self.angle = (self.angle + lean * self.drift * TICK.as_secs_f32() + landed).clamp(-60.0, 60.0);
                angles.push(self.angle);
            }
            angles
        }
    }

    /// How often the angle changes sign.
    fn crossings(angles: &[f32]) -> usize {
        angles.windows(2).filter(|pair| pair[0].signum() != pair[1].signum()).count()
    }

    fn worst(angles: &[f32]) -> f32 {
        angles.iter().fold(0.0f32, |most, angle| most.max(angle.abs()))
    }

    #[test]
    fn the_samples_owner_saved_pass_the_angle_check() {
        // Rotation at 0x32C, then the render cache at 0xD0 (angle, sine, cosine), from the deep samples.
        let samples = [
            (21.175, [20.469, 0.3497, 0.9369]),
            (-33.352, [-33.352, -0.5498, 0.8353]),
            (-11.804, [-10.985, -0.1905, 0.9817]),
            (49.332, [48.419, 0.7480, 0.6637]),
            (0.0, [0.0, 0.0, 1.0]),
        ];
        for (rotation, cache) in samples {
            assert_eq!(checked_angle(rotation, cache), Some(rotation), "{rotation}");
        }
    }

    #[test]
    fn an_angle_whose_cache_disagrees_or_is_garbage_is_refused() {
        assert_eq!(checked_angle(20.0, [20.0, 0.9, 0.1]), None, "sine and cosine of another angle");
        assert_eq!(checked_angle(20.0, [-40.0, -0.6428, 0.7660]), None, "the cache is far from the Rotation");
        assert_eq!(checked_angle(1.0e9, [0.0, 0.0, 1.0]), None);
        assert_eq!(checked_angle(f32::NAN, [0.0, 0.0, 1.0]), None);
        assert_eq!(checked_angle(0.0, [0.0, 0.0, 0.0]), None, "zeroed memory is no angle");
    }

    #[test]
    fn the_keys_are_fixed_q_throws_left_and_e_throws_right() {
        assert_eq!((LOWER_KEY, RAISE_KEY), (Key::Q, Key::E));
        assert_eq!(key_for(12.0), Key::Q);
        assert_eq!(key_for(-12.0), Key::E);
    }

    /// Presses sent in one second with the needle read at `angle` all the time, as if no jump ever landed.
    fn presses_in_a_second_at(angle: f32) -> usize {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        for n in 0..120 {
            balancer.tick(t0 + TICK * n, at(angle), None, true, &mut keys);
        }
        keys.downs.len()
    }

    #[test]
    fn it_presses_more_the_closer_the_needle_is_to_the_red_and_never_near_0() {
        let counts: Vec<usize> = [10.0, 20.0, 35.0, 50.0].iter().map(|&angle| presses_in_a_second_at(angle)).collect();
        assert_eq!(counts[0], 0, "within a jump of 0 nothing is pressed");
        assert!(counts.windows(2).all(|pair| pair[0] < pair[1]), "{counts:?}");
        assert!(counts[3] <= 20, "never above 20 a second: {counts:?}");
        assert_eq!(presses_in_a_second_at(-35.0), counts[2], "both sides alike");
    }

    #[test]
    fn a_press_waits_for_the_jumps_on_their_way() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(20.0), None, true, &mut keys);
        balancer.tick(t0 + secs(0.06), at(25.0), None, true, &mut keys);
        assert_eq!(keys.downs, [Key::Q], "20 + 5 of run, less the jump on its way, is under a jump");
        balancer.tick(t0 + secs(0.07), at(25.0 - JUMP_DEG), None, true, &mut keys);
        balancer.tick(t0 + secs(0.2), at(16.0), None, true, &mut keys);
        assert_eq!(keys.downs, [Key::Q, Key::Q], "the jump landed, so the next one may go");
    }

    #[test]
    fn the_first_press_goes_out_on_the_first_tick_and_the_key_goes_up_after_a_tap() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        assert_eq!(balancer.tick(t0, at(-20.0), None, true, &mut keys), [Event::Started]);
        assert_eq!(keys.downs, [Key::E]);
        balancer.tick(t0 + Duration::from_millis(8), at(-20.0), None, true, &mut keys);
        assert!(keys.ups.is_empty(), "still down");
        balancer.tick(t0 + KEY_HOLD, at(-20.0), None, true, &mut keys);
        assert_eq!(keys.ups, [Key::E]);
        let (mut balancer, mut keys) = (Balancer::default(), Keys::default());
        balancer.tick(t0, at(30.0), None, true, &mut keys);
        assert_eq!(keys.downs, [Key::Q]);
    }

    #[test]
    fn the_needle_is_kept_within_30_degrees_for_a_whole_round_from_near_and_from_far() {
        for delay_ms in [30, 45, 60] {
            for start in [5.0, -5.0, 45.0, -45.0] {
                let mut needle = Needle::new(start, delay_ms);
                let (mut balancer, mut keys) = (Balancer::default(), Keys::default());
                let angles = needle.run(&mut balancer, &mut keys, Instant::now(), 10.0);
                let settled = &angles[(0.5 / TICK.as_secs_f64()) as usize..];
                println!(
                    "delay {delay_ms} ms, start {start:+}: worst {:.1} after 0.5 s ({:.1} overall), {} crossings of 0 after 0.5 s, {} presses",
                    worst(settled),
                    worst(&angles),
                    crossings(settled),
                    keys.downs.len()
                );
                assert!(worst(settled) < 30.0, "delay {delay_ms}, start {start}: worst {}", worst(settled));
                if start.abs() < 10.0 {
                    assert!(worst(&angles) < 30.0, "delay {delay_ms}, start {start}: worst {}", worst(&angles));
                }
                assert!(crossings(settled) <= 2, "delay {delay_ms}, start {start}: {} crossings", crossings(settled));
                assert!(keys.downs.len().abs_diff(keys.ups.len()) <= 1, "every press is let go");
            }
        }
    }

    #[test]
    fn a_smaller_jump_and_a_faster_runaway_are_still_held() {
        for (jump, drift) in [(14.04, 110.0), (14.33, 92.0), (15.7, 100.0)] {
            let mut needle = Needle { jump, drift, ..Needle::new(20.0, 50) };
            let (mut balancer, mut keys) = (Balancer::default(), Keys::default());
            let angles = needle.run(&mut balancer, &mut keys, Instant::now(), 10.0);
            let settled = &angles[(0.5 / TICK.as_secs_f64()) as usize..];
            println!("jump {jump}, drift {drift}: worst {:.1}, {} crossings", worst(settled), crossings(settled));
            assert!(worst(settled) < 30.0, "jump {jump}, drift {drift}: worst {}", worst(settled));
            assert!(crossings(settled) <= 2, "jump {jump}, drift {drift}: {} crossings", crossings(settled));
        }
    }

    #[test]
    fn a_needle_in_the_deadband_gets_no_press() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        for n in 0..100 {
            balancer.tick(t0 + TICK * n, at(if n % 2 == 0 { 2.0 } else { -2.0 }), None, true, &mut keys);
        }
        assert!(keys.downs.is_empty());
        assert!(balancer.is_active());
    }

    #[test]
    fn nothing_is_pressed_when_roblox_is_not_in_front_and_a_held_key_goes_up() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(40.0), None, true, &mut keys);
        assert_eq!(keys.downs, [Key::Q]);
        for n in 1..100 {
            balancer.tick(t0 + TICK * n, at(40.0), None, false, &mut keys);
        }
        assert_eq!(keys.downs, [Key::Q], "no press while behind");
        assert_eq!(keys.ups, [Key::Q], "the press under way was let go at once");
        assert!(balancer.is_active(), "the minigame is still tracked");
    }

    #[test]
    fn nothing_is_pressed_when_the_angle_failed_its_check_and_it_is_told_once() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        let bad = Some(NukeState { angle_deg: None, seconds_left: Some(5), finished: false });
        let events: Vec<Event> = (0..100).flat_map(|n| balancer.tick(t0 + TICK * n, bad, None, true, &mut keys)).collect();
        assert!(keys.downs.is_empty());
        assert_eq!(events, [Event::Started, Event::BadAngle]);
    }

    #[test]
    fn a_won_minigame_stops_the_presses_and_ends_as_won_after_the_grace() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        assert_eq!(balancer.tick(t0, at(30.0), None, true, &mut keys), [Event::Started]);
        let won = Some(NukeState { angle_deg: Some(30.0), seconds_left: Some(0), finished: true });
        balancer.tick(t0 + secs(0.1), won, None, true, &mut keys);
        assert_eq!(keys.downs.len(), 1, "no press once it is won");
        assert!(balancer.tick(t0 + secs(0.2), None, None, true, &mut keys).is_empty(), "one missed read does not end it");
        assert!(balancer.tick(t0 + secs(0.3), None, None, true, &mut keys).is_empty());
        let ended = balancer.tick(t0 + secs(0.5), None, None, true, &mut keys);
        let verdict = Verdict::Shown { evidence: Evidence::FinishedLabel, after_gauge: None };
        assert_eq!(ended, [Event::Ended { taps: 1, duration: secs(0.2), verdict }]);
        assert_eq!(balancer.last_result(), Some(verdict));
        assert!(!balancer.wants_signals(), "nothing more to look for");
        assert!(!balancer.is_active());
        assert_eq!(keys.ups, [Key::Q]);
    }

    #[test]
    fn a_read_that_comes_back_within_the_grace_keeps_the_same_minigame() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(30.0), None, true, &mut keys);
        balancer.tick(t0 + secs(0.1), None, None, true, &mut keys);
        assert!(balancer.tick(t0 + secs(0.2), at(30.0), None, true, &mut keys).is_empty(), "no second Started");
        assert_eq!(balancer.taps(), 2);
    }

    #[test]
    fn a_cancel_lets_a_held_key_go() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(-30.0), None, true, &mut keys);
        assert!(matches!(balancer.cancel(t0, &mut keys), Some(Event::Ended { taps: 1, verdict: Verdict::Unknown, .. })));
        assert_eq!(keys.ups, [Key::E]);
        assert!(!balancer.is_active());
    }

    /// The end signals as the template has them: label hidden, sounds quiet, Center on screen.
    fn quiet() -> EndSignals {
        EndSignals {
            finished_visible: Some(false),
            finished_transparency: None,
            center_visible: Some(true),
            center_y: Some(614.0),
            gui_enabled: Some(true),
            success_playing: Some(false),
            fail_playing: Some(false),
        }
    }

    /// Plays a round of one second with `during` as the signals, then the gauge leaves the screen and `after`
    /// gives the signals at each time after that. Returns every event.
    fn round_then(during: Option<EndSignals>, after: impl Fn(Duration) -> Option<EndSignals>) -> (Balancer, Vec<Event>) {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        let mut events = Vec::new();
        for n in 0..120 {
            events.extend(balancer.tick(t0 + TICK * n, at(5.0), during, true, &mut keys));
        }
        let gone = t0 + TICK * 120;
        for n in 0..600 {
            let since = TICK * n;
            events.extend(balancer.tick(gone + since, None, after(since), true, &mut keys));
        }
        (balancer, events)
    }

    fn result_of(events: &[Event]) -> Option<Verdict> {
        events.iter().find_map(|event| match event {
            Event::Result { verdict } => Some(*verdict),
            _ => None,
        })
    }

    fn ended_verdict(events: &[Event]) -> Option<Verdict> {
        events.iter().find_map(|event| match event {
            Event::Ended { verdict, .. } => Some(*verdict),
            _ => None,
        })
    }

    #[test]
    fn a_label_that_shows_only_after_the_gauge_left_is_a_win() {
        let label_late = |since: Duration| Some(EndSignals { finished_visible: Some(since >= secs(1.2)), center_y: Some(3174.0), ..quiet() });
        let (balancer, events) = round_then(Some(quiet()), label_late);
        assert_eq!(ended_verdict(&events), Some(Verdict::Awaited), "nothing showed while the gauge was up");
        let Some(Verdict::Shown { evidence, after_gauge: Some(after) }) = result_of(&events) else { panic!("{events:?}") };
        assert_eq!(evidence, Evidence::FinishedLabel);
        assert!((secs(1.19)..secs(1.25)).contains(&after), "{after:?}");
        assert!(evidence.won());
        assert!(!balancer.wants_signals() && balancer.last_result().is_some());
        assert_eq!(events.iter().filter(|event| matches!(event, Event::Result { .. })).count(), 1, "one result");
    }

    #[test]
    fn the_success_sound_is_a_win_and_the_fail_sound_a_loss() {
        let (_, events) = round_then(Some(quiet()), |since| Some(EndSignals { success_playing: Some(since >= secs(0.5)), ..quiet() }));
        assert!(matches!(result_of(&events), Some(Verdict::Shown { evidence: Evidence::SuccessSound, .. })), "{events:?}");
        let (_, events) = round_then(Some(quiet()), |since| Some(EndSignals { fail_playing: Some(since >= secs(0.1)), ..quiet() }));
        let verdict = result_of(&events).or(ended_verdict(&events));
        assert!(matches!(verdict, Some(Verdict::Shown { evidence: Evidence::FailSound, .. })), "{events:?}");
        assert!(verdict.unwrap().describe().starts_with("lost"));
        let fail_while_up = Some(EndSignals { fail_playing: Some(true), ..quiet() });
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(5.0), Some(quiet()), true, &mut keys);
        balancer.tick(t0 + TICK, at(5.0), fail_while_up, true, &mut keys);
        let ended = balancer.cancel(t0 + TICK * 2, &mut keys);
        assert!(matches!(ended, Some(Event::Ended { verdict: Verdict::Shown { evidence: Evidence::FailSound, after_gauge: None }, .. })), "{ended:?}");
    }

    #[test]
    fn nothing_readable_is_an_unknown_result_never_a_loss() {
        for during in [None, Some(quiet())] {
            let (balancer, events) = round_then(during, |_| during);
            assert_eq!(ended_verdict(&events), Some(Verdict::Awaited));
            assert_eq!(result_of(&events), Some(Verdict::Unknown), "{events:?}");
            assert!(balancer.last_result().is_some_and(|verdict| verdict.describe().starts_with("result unknown")));
            assert!(!balancer.wants_signals(), "the look stops after the wait");
        }
    }

    #[test]
    fn a_sound_already_playing_or_a_flag_never_read_quiet_is_no_result() {
        let stuck = Some(EndSignals { success_playing: Some(true), fail_playing: Some(true), ..quiet() });
        let (_, events) = round_then(stuck, |_| stuck);
        assert_eq!(result_of(&events), Some(Verdict::Unknown), "{events:?}");
        let both = |since: Duration| Some(EndSignals { success_playing: Some(since > secs(0.3)), fail_playing: Some(since > secs(0.3)), ..quiet() });
        let (_, events) = round_then(Some(quiet()), both);
        assert_eq!(result_of(&events), Some(Verdict::Unknown), "both at once say nothing: {events:?}");
    }

    #[test]
    fn a_label_that_is_visible_but_fully_transparent_is_not_showing() {
        let clear = |since: Duration| Some(EndSignals { finished_visible: Some(true), finished_transparency: Some(if since > secs(2.0) { 0.0 } else { 1.0 }), ..quiet() });
        let (_, events) = round_then(Some(quiet()), clear);
        let Some(Verdict::Shown { evidence: Evidence::FinishedLabel, after_gauge: Some(after) }) = result_of(&events) else { panic!("{events:?}") };
        assert!(after > secs(2.0), "{after:?}");
    }

    #[test]
    fn a_new_round_before_the_result_showed_leaves_the_last_one_unknown_and_a_cancel_too() {
        let (mut balancer, mut keys, t0) = (Balancer::default(), Keys::default(), Instant::now());
        balancer.tick(t0, at(5.0), Some(quiet()), true, &mut keys);
        balancer.tick(t0 + secs(0.1), None, Some(quiet()), true, &mut keys);
        let ended = balancer.tick(t0 + secs(0.4), None, Some(quiet()), true, &mut keys);
        assert!(matches!(ended[..], [Event::Ended { verdict: Verdict::Awaited, .. }]), "{ended:?}");
        assert!(!balancer.is_active() && balancer.wants_signals());
        let next = balancer.tick(t0 + secs(1.0), at(5.0), Some(quiet()), true, &mut keys);
        assert_eq!(next, [Event::Result { verdict: Verdict::Unknown }, Event::Started]);
        balancer.tick(t0 + secs(1.1), None, Some(quiet()), true, &mut keys);
        balancer.tick(t0 + secs(1.4), None, Some(quiet()), true, &mut keys);
        assert_eq!(balancer.cancel(t0 + secs(1.5), &mut keys), Some(Event::Result { verdict: Verdict::Unknown }));
        assert!(!balancer.wants_signals());
    }
}
