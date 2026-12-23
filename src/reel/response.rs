// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Bar response learner. Learns, per catch, what holding and releasing do to
//! the bar (signed acceleration), its top speed and how much speed it keeps
//! when it bounces off a track end. Starts from a neutral prior and never
//! assumes a rod: enchants change these numbers.

use super::{fit_line, ReelDecision, Sample, Track};

/// Neutral prior: hold pushes right, release pushes left, 1 track/s^2.
/// A repeated bar reading in open track counts as a stop only after this long (a slow game frame is shorter).
/// A change this many usual frame times after the last one is a late frame.
const LATE_FRAME_FACTOR: f64 = 2.5;
/// Never call a frame late below this, so a fast game's jitter is not a late frame.
const LATE_FRAME_MIN_S: f64 = 0.035;
/// How fast the usual frame time follows the game.
const FRAME_DT_GAIN: f64 = 0.1;
const SEGMENT_STILL_S: f64 = 0.25;
const PRIOR_ACCEL: f64 = 1.0;
/// Neutral prior for the share of speed kept in a bounce.
const PRIOR_RESTITUTION: f64 = 0.5;
/// Wait after the input reaches the bar before fitting.
const SETTLE_S: f64 = 0.03;
/// Length of one acceleration fit.
const FIT_SPAN_S: f64 = 0.10;
const MIN_FIT_SAMPLES: usize = 4;
/// Samples this close to a track end are not used for acceleration.
const WALL_BAND: f64 = 0.03;
/// Accepted acceleration magnitudes (track/s^2).
const ACCEL_MIN: f64 = 0.05;
const ACCEL_MAX: f64 = 20.0;
/// A sample within this factor of the estimate agrees with it.
const AGREE_FACTOR: f64 = 2.5;
/// This many disagreeing samples in a row replace the estimate.
const REPLACE_RUN: u32 = 3;
/// Samples per input before the estimate counts as settled.
const SETTLED_COUNT: u32 = 3;
/// An input that turns to the other's side at under this share of the other's size is a weak push, not an
/// inverted bar.
const WEAK_SHARE: f64 = 0.7;
/// Newer samples never weigh less than this.
const MIN_GAIN: f64 = 0.1;
/// Fits at speed are noisier (timing jitter): at this speed a fit counts half,
/// and above the limit only its direction is used.
const HALF_WEIGHT_SPEED: f64 = 0.15;
const SIZE_SPEED_LIMIT: f64 = 0.25;
/// Pushed along its motion, at speed, yet gaining less than this share of the
/// expected acceleration between two fits: the bar is at its top speed.
const PLATEAU_RATIO: f64 = 0.2;
const PLATEAU_SPEED: f64 = 0.15;
/// A measured speed this far above the top speed raises it.
const TOP_SPEED_SLACK: f64 = 1.05;
const SPEED_SAMPLES: usize = 4;
/// Fits this close to the top speed are not used for acceleration.
const NEAR_TOP_SPEED: f64 = 0.85;
/// Resting this close to a track end for this long means the input pushes into it.
const STALL_EPS: f64 = 0.004;
const STALL_S: f64 = 0.15;
/// Bounce detection: samples per side, least speed in, tolerances.
const BOUNCE_SIDE: usize = 3;
const BOUNCE_MIN_IN: f64 = 0.2;
const BOUNCE_OUT_SLACK: f64 = 0.02;
const BOUNCE_WALL_TOL: f64 = 0.02;
const BOUNCE_SETTLE_S: f64 = 0.08;
const BOUNCE_GAIN: f64 = 0.4;
const RECENT_SPAN_S: f64 = 0.3;

/// Bar centre range: the bar stays inside the track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Limits {
    pub lo: f64,
    pub hi: f64,
}

impl Limits {
    pub fn for_width(width: f64) -> Self {
        let half = (width / 2.0).clamp(0.0, 0.5);
        Self { lo: half, hi: 1.0 - half }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Push {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BarState {
    pub x: f64,
    pub v: f64,
}

/// What the learner currently believes about the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BarModel {
    /// Signed acceleration while holding / released (track/s^2).
    pub hold_accel: f64,
    pub release_accel: f64,
    /// Top speed (track/s), once seen.
    pub max_speed: Option<f64>,
    /// Share of speed kept in a bounce off a track end.
    pub restitution: f64,
}

impl BarModel {
    pub fn accel(&self, input: ReelDecision) -> f64 {
        match input {
            ReelDecision::Hold => self.hold_accel,
            ReelDecision::Release => self.release_accel,
        }
    }

    /// "Push right" is whichever input has the larger acceleration.
    pub fn input_for(&self, push: Push) -> ReelDecision {
        let hold_is_right = self.hold_accel > self.release_accel;
        match (push, hold_is_right) {
            (Push::Right, true) | (Push::Left, false) => ReelDecision::Hold,
            _ => ReelDecision::Release,
        }
    }

    /// Acceleration magnitude available in a direction.
    pub fn strength(&self, push: Push) -> f64 {
        self.accel(self.input_for(push)).abs().max(ACCEL_MIN)
    }

    /// Moves the state forward by `step.0` seconds under one input, inside the
    /// limits. Returns true on a bounce.
    pub fn step_within(&self, state: &mut BarState, input: ReelDecision, step: (f64, Limits)) -> bool {
        let (dt, limits) = step;
        state.v += self.accel(input) * dt;
        if let Some(top) = self.max_speed {
            state.v = state.v.clamp(-top, top);
        }
        state.x += state.v * dt;
        let hit_low = state.x < limits.lo;
        let hit_high = state.x > limits.hi;
        if hit_low || hit_high {
            state.x = state.x.clamp(limits.lo, limits.hi);
            let inward = if hit_low { state.v < 0.0 } else { state.v > 0.0 };
            if inward {
                state.v = -state.v * self.restitution;
            }
        }
        hit_low || hit_high
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ignored,
    Refined,
    Replaced,
}

#[derive(Debug, Clone, Copy)]
struct AccelEstimate {
    value: f64,
    /// Accepted samples. Zero means the value is still the prior.
    count: u32,
    odd_run: u32,
}

impl AccelEstimate {
    fn prior(value: f64) -> Self {
        Self { value, count: 0, odd_run: 0 }
    }

    fn agrees(&self, accel: f64) -> bool {
        let ratio = accel / self.value;
        ratio > 1.0 / AGREE_FACTOR && ratio < AGREE_FACTOR
    }

    fn observe(&mut self, accel: f64, weight: f64) -> Verdict {
        if !(ACCEL_MIN..=ACCEL_MAX).contains(&accel.abs()) {
            return Verdict::Ignored;
        }
        if self.count == 0 {
            *self = Self { value: accel, count: 1, odd_run: 0 };
            return Verdict::Replaced;
        }
        if self.agrees(accel) {
            self.count += 1;
            self.odd_run = 0;
            let gain = (1.0 / f64::from(self.count)).max(MIN_GAIN) * weight;
            self.value += gain * (accel - self.value);
            return Verdict::Refined;
        }
        self.odd_run += 1;
        if self.odd_run < REPLACE_RUN {
            return Verdict::Ignored;
        }
        *self = Self { value: accel, count: 1, odd_run: 0 };
        Verdict::Replaced
    }

    /// The input is known to push this way (+1 right, -1 left); size unknown.
    fn observe_direction(&mut self, direction: f64) -> Verdict {
        if self.value * direction > 0.0 {
            return Verdict::Ignored;
        }
        *self = Self::prior(self.value.abs() * direction);
        Verdict::Replaced
    }

    /// A fit too noisy for its size: only a run of opposite directions counts.
    fn observe_rough(&mut self, accel: f64) -> Verdict {
        if accel * self.value > 0.0 || accel.abs() < ACCEL_MIN {
            self.odd_run = 0;
            return Verdict::Ignored;
        }
        self.odd_run += 1;
        if self.odd_run < REPLACE_RUN {
            return Verdict::Ignored;
        }
        self.observe_direction(accel.signum())
    }

    fn mirror(&mut self) {
        *self = Self::prior(-self.value);
    }
}

/// One bar reading for the learner.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BarReading {
    pub sample: Sample,
    pub input: ReelDecision,
    pub limits: Limits,
    /// Seconds the input takes to reach the bar.
    pub latency: f64,
}

#[derive(Debug, Clone, Copy)]
struct BounceCandidate {
    since: f64,
    score: f64,
    restitution: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct ResponseLearner {
    hold: AccelEstimate,
    release: AccelEstimate,
    max_speed: Option<f64>,
    /// Previous fit of the current constant-input stretch.
    last_fit: Option<Curve>,
    restitution: f64,
    bounce_seen: bool,
    input: Option<ReelDecision>,
    previous_input: Option<ReelDecision>,
    input_since: f64,
    segment: Track,
    stall_since: Option<f64>,
    recent: Track,
    candidate: Option<BounceCandidate>,
    /// The last reading that changed, and the usual time between changes (the game's frame time).
    last_change: Option<Sample>,
    frame_dt: Option<f64>,
}

impl ResponseLearner {
    pub fn new() -> Self {
        Self {
            hold: AccelEstimate::prior(PRIOR_ACCEL),
            release: AccelEstimate::prior(-PRIOR_ACCEL),
            max_speed: None,
            last_fit: None,
            restitution: PRIOR_RESTITUTION,
            bounce_seen: false,
            input: None,
            previous_input: None,
            input_since: 0.0,
            // The bar only stands still against a wall, which is handled apart: a repeated reading in open
            // track is a frame the game was slow to draw, and fitting it as a stop spoils the learned push.
            segment: Track::with_still_gap(1.0, SEGMENT_STILL_S),
            stall_since: None,
            recent: Track::new(RECENT_SPAN_S),
            candidate: None,
            last_change: None,
            frame_dt: None,
        }
    }

    /// The usual time between two game frames, once seen.
    pub fn frame_time(&self) -> Option<f64> {
        self.frame_dt
    }

    pub fn model(&self) -> BarModel {
        BarModel {
            hold_accel: self.hold.value,
            release_accel: self.release.value,
            max_speed: self.max_speed,
            restitution: self.restitution,
        }
    }

    /// Both accelerations have been measured at least once.
    pub fn learned(&self) -> bool {
        self.hold.count > 0 && self.release.count > 0
    }

    /// Both accelerations have been measured several times.
    pub fn settled(&self) -> bool {
        self.hold.count >= SETTLED_COUNT && self.release.count >= SETTLED_COUNT
    }

    #[cfg(test)]
    pub fn bounce_seen(&self) -> bool {
        self.bounce_seen
    }

    /// Shortest constant-input time that yields one acceleration sample.
    pub fn sample_time(latency: f64) -> f64 {
        latency + SETTLE_S + FIT_SPAN_S
    }

    /// Drops motion history (after a gap in the readings). Keeps what was learned.
    pub fn forget_motion(&mut self) {
        self.input = None;
        self.previous_input = None;
        self.last_fit = None;
        self.segment.clear();
        self.recent.clear();
        self.stall_since = None;
        self.candidate = None;
    }

    pub fn observe(&mut self, reading: BarReading) {
        let t = reading.sample.t;
        self.watch_frames(reading.sample);
        if self.input != Some(reading.input) {
            self.previous_input = self.input.replace(reading.input);
            self.input_since = t;
            self.last_fit = None;
            self.segment.clear();
            self.stall_since = None;
        }
        self.watch_bounce(reading);
        if t < self.input_since + reading.latency + SETTLE_S {
            return;
        }
        if near_wall(reading.sample.x, reading.limits).is_some() {
            self.segment.clear();
            self.last_fit = None;
            self.watch_stall(reading);
            return;
        }
        self.stall_since = None;
        self.segment.push(reading.sample);
        if self.segment.len() >= MIN_FIT_SAMPLES && self.segment.duration() >= FIT_SPAN_S {
            if let Some(curve) = fit_curve(&self.segment) {
                self.accept(reading.input, curve);
            }
            self.segment.clear();
        }
    }

    /// A frame the game drew late shows the bar jumped: a fit across it reads as a far stronger push than
    /// the real one. So a late frame starts the fit again instead of joining it.
    fn watch_frames(&mut self, sample: Sample) {
        let Some(last) = self.last_change else {
            self.last_change = Some(sample);
            return;
        };
        if sample.x == last.x {
            return;
        }
        let gap = sample.t - last.t;
        let usual = *self.frame_dt.get_or_insert(gap);
        if gap > (LATE_FRAME_FACTOR * usual).max(LATE_FRAME_MIN_S) {
            self.segment.clear();
            self.last_fit = None;
        } else {
            self.frame_dt = Some(usual + FRAME_DT_GAIN * (gap - usual));
        }
        self.last_change = Some(sample);
    }

    fn estimates(&mut self, input: ReelDecision) -> (&mut AccelEstimate, &mut AccelEstimate) {
        match input {
            ReelDecision::Hold => (&mut self.hold, &mut self.release),
            ReelDecision::Release => (&mut self.release, &mut self.hold),
        }
    }

    fn accept(&mut self, input: ReelDecision, curve: Curve) {
        let speed = curve.v.abs();
        let known = *self.estimates(input).0;
        // Speed change between two fits is far less noisy than one fit's curve.
        let between = self.last_fit.replace(curve).map(|last| (curve.v - last.v) / (curve.t - last.t));
        let along = known.value * curve.v > 0.0;
        if between.is_some_and(|accel| accel.abs() < PLATEAU_RATIO * known.value.abs()) && along && speed > PLATEAU_SPEED {
            self.max_speed = Some(self.max_speed.map_or(speed, |top| top + 0.5 * (speed - top)));
            return;
        }
        if self.max_speed.is_some_and(|top| speed > NEAR_TOP_SPEED * top) {
            return;
        }
        let estimate = self.estimates(input).0;
        let verdict = match between {
            Some(accel) => estimate.observe(accel, 1.0),
            None if speed > SIZE_SPEED_LIMIT && estimate.count > 0 => estimate.observe_rough(curve.accel),
            None => estimate.observe(curve.accel, 1.0 / (1.0 + (speed / HALF_WEIGHT_SPEED).powi(2))),
        };
        self.settle_signs(input, verdict);
    }

    /// The bar was just seen moving faster than the believed top speed.
    fn raise_top_speed(&mut self) {
        let count = self.recent.len();
        let Some(top) = self.max_speed else { return };
        if count < SPEED_SAMPLES {
            return;
        }
        let Some(line) = fit_line(self.recent.iter().skip(count - SPEED_SAMPLES)) else { return };
        if line.v.abs() > TOP_SPEED_SLACK * top {
            self.max_speed = Some(line.v.abs());
        }
    }

    /// The two inputs push opposite ways. When one input's direction has just
    /// been replaced and the other still claims the same direction, the other
    /// is flipped back to a prior (this is what follows an inverting rod).
    ///
    /// Not when the other is settled and clearly stronger: then both push the same way, the changed one
    /// weaker. Castbound does this late in a Perfect Catch (its Control falls to -0.16, so holding only slows
    /// the fall); flipping the other there made the controller let go to push right, and the bar went limp.
    fn settle_signs(&mut self, input: ReelDecision, verdict: Verdict) {
        let (changed, other) = self.estimates(input);
        let same_side = changed.value * other.value > 0.0;
        let weaker = other.count >= SETTLED_COUNT && changed.value.abs() < WEAK_SHARE * other.value.abs();
        if same_side && !weaker && (verdict == Verdict::Replaced || other.count == 0) {
            other.mirror();
        }
    }

    fn watch_stall(&mut self, reading: BarReading) {
        let x = reading.sample.x;
        let resting = (x - reading.limits.lo).abs() < STALL_EPS || (x - reading.limits.hi).abs() < STALL_EPS;
        if !resting {
            self.stall_since = None;
            return;
        }
        let t = reading.sample.t;
        let since = *self.stall_since.get_or_insert(t);
        if t - since < STALL_S {
            return;
        }
        self.stall_since = Some(t);
        let direction = if x < 0.5 { -1.0 } else { 1.0 };
        let verdict = self.estimates(reading.input).0.observe_direction(direction);
        self.settle_signs(reading.input, verdict);
    }

    fn watch_bounce(&mut self, reading: BarReading) {
        let t = reading.sample.t;
        if self.recent.push(reading.sample) {
            self.raise_top_speed();
            if let Some(found) = self.find_bounce(reading) {
                let better = self.candidate.is_none_or(|kept| found.score > kept.score);
                let since = self.candidate.map_or(t, |kept| kept.since);
                if better {
                    self.candidate = Some(BounceCandidate { since, ..found });
                }
            }
        }
        let Some(kept) = self.candidate else { return };
        if t - kept.since < BOUNCE_SETTLE_S {
            return;
        }
        let blend = if self.bounce_seen { BOUNCE_GAIN } else { 1.0 };
        self.restitution += blend * (kept.restitution - self.restitution);
        self.bounce_seen = true;
        self.candidate = None;
        self.recent.keep_last(1);
    }

    /// Acceleration in effect over `span`, if one input covered all of it.
    fn steady_accel(&self, span: (f64, f64), latency: f64) -> Option<f64> {
        let arrives = self.input_since + latency;
        let input = if arrives <= span.0 {
            self.input
        } else if arrives >= span.1 {
            self.previous_input
        } else {
            None
        };
        input.map(|input| self.model().accel(input))
    }

    /// Looks for "straight in, straight out, meeting at a track end" in the
    /// newest samples. A turn made by the input alone does not meet at the end.
    /// Both speeds are carried to the moment of impact with the known acceleration.
    fn find_bounce(&self, reading: BarReading) -> Option<BounceCandidate> {
        let count = self.recent.len();
        if count < 2 * BOUNCE_SIDE {
            return None;
        }
        let newest = self.recent.iter().skip(count - 2 * BOUNCE_SIDE);
        let span = (newest.clone().next()?.t, reading.sample.t);
        let before = fit_line(newest.clone().take(BOUNCE_SIDE))?;
        let after = fit_line(newest.skip(BOUNCE_SIDE))?;
        let (wall, toward) = if before.v < 0.0 { (reading.limits.lo, -1.0) } else { (reading.limits.hi, 1.0) };
        if before.v * toward < BOUNCE_MIN_IN || after.v * toward > BOUNCE_OUT_SLACK {
            return None;
        }
        let meet_t = ((after.x - after.v * after.t) - (before.x - before.v * before.t)) / (before.v - after.v);
        let meet_x = before.x + before.v * (meet_t - before.t);
        if (meet_x - wall).abs() > BOUNCE_WALL_TOL {
            return None;
        }
        let accel = self.steady_accel(span, reading.latency)?;
        let speed_in = (before.v + accel * (meet_t - before.t)) * toward;
        let speed_out = -(after.v - accel * (after.t - meet_t)) * toward;
        if speed_in < BOUNCE_MIN_IN {
            return None;
        }
        Some(BounceCandidate {
            since: 0.0,
            score: speed_in + speed_out,
            restitution: (speed_out / speed_in).clamp(0.0, 1.0),
        })
    }
}

fn near_wall(x: f64, limits: Limits) -> Option<Push> {
    if x < limits.lo + WALL_BAND {
        return Some(Push::Left);
    }
    (x > limits.hi - WALL_BAND).then_some(Push::Right)
}

/// Speed and acceleration at the middle of a constant-input stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Curve {
    t: f64,
    v: f64,
    accel: f64,
}

/// Least-squares parabola through the samples, on centred times.
fn fit_curve(track: &Track) -> Option<Curve> {
    let n = track.len() as f64;
    let t_mean = track.iter().map(|s| s.t).sum::<f64>() / n;
    let moment = |power: i32| track.iter().map(|s| (s.t - t_mean).powi(power)).sum::<f64>();
    let mixed = |power: i32| track.iter().map(|s| (s.t - t_mean).powi(power) * s.x).sum::<f64>();
    let (s2, s3, s4) = (moment(2), moment(3), moment(4));
    let (b0, b1, b2) = (mixed(0), mixed(1), mixed(2));
    // Normal equations with the first moment zero:
    // [n 0 s2; 0 s2 s3; s2 s3 s4] * [c0 c1 c2] = [b0 b1 b2]
    let det = n * (s2 * s4 - s3 * s3) - s2 * s2 * s2;
    if det.abs() < f64::MIN_POSITIVE || s2 <= 0.0 {
        return None;
    }
    let c2 = (n * (s2 * b2 - s3 * b1) - s2 * s2 * b0) / det;
    let c1 = (b1 - s3 * c2) / s2;
    let curve = Curve { t: t_mean, v: c1, accel: 2.0 * c2 };
    (curve.v.is_finite() && curve.accel.is_finite()).then_some(curve)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replays a reel trace (`REPLAY=path/to/reel.csv`) through the learner and prints its model as it goes.
    #[test]
    #[ignore = "a tool: run by hand with REPLAY set"]
    fn replay_a_trace() {
        let Ok(path) = std::env::var("REPLAY") else { return };
        let text = std::fs::read_to_string(path).expect("trace");
        let mut learner = ResponseLearner::new();
        let mut last = None;
        for line in text.lines().skip(1) {
            let cells: Vec<f64> = line.split(',').filter_map(|cell| cell.parse().ok()).collect();
            let [ms, _fish, bar, width, held, ..] = cells[..] else { continue };
            let input = if held > 0.5 { ReelDecision::Hold } else { ReelDecision::Release };
            learner.observe(BarReading { sample: Sample { t: ms / 1000.0, x: bar }, input, limits: Limits::for_width(width), latency: 0.05 });
            let model = learner.model();
            let now = (model.hold_accel.signum(), model.release_accel.signum());
            if last != Some(now) || (ms as u64) % 500 < 9 {
                println!("{ms:>6} bar {bar:.3} held {held} hold {:+.3} release {:+.3}", model.hold_accel, model.release_accel);
                last = Some(now);
            }
        }
    }

    fn reading(t: f64, x: f64, input: ReelDecision) -> BarReading {
        BarReading { sample: Sample { t, x }, input, limits: Limits::for_width(0.3), latency: 0.0 }
    }

    /// Feeds a constant-acceleration stretch starting at rest at 0.5.
    fn feed_stretch(learner: &mut ResponseLearner, start: f64, push: (ReelDecision, f64)) {
        for i in 0..40 {
            let dt = f64::from(i) * 0.008;
            let x = 0.5 + 0.5 * push.1 * dt * dt;
            learner.observe(reading(start + dt, x, push.0));
        }
    }

    #[test]
    fn first_samples_replace_the_prior() {
        let mut learner = ResponseLearner::new();
        feed_stretch(&mut learner, 0.0, (ReelDecision::Hold, 1.43));
        feed_stretch(&mut learner, 1.0, (ReelDecision::Release, -1.51));
        let model = learner.model();
        assert!(learner.learned());
        assert!((model.hold_accel / 1.43 - 1.0).abs() < 0.05, "{}", model.hold_accel);
        assert!((model.release_accel / -1.51 - 1.0).abs() < 0.05, "{}", model.release_accel);
        assert_eq!(model.input_for(Push::Right), ReelDecision::Hold);
    }

    #[test]
    fn inverted_bar_flips_both_directions() {
        let mut learner = ResponseLearner::new();
        feed_stretch(&mut learner, 0.0, (ReelDecision::Hold, -1.0));
        let model = learner.model();
        assert!(model.hold_accel < 0.0 && model.release_accel > 0.0);
        assert_eq!(model.input_for(Push::Right), ReelDecision::Release);
    }

    #[test]
    fn a_weak_hold_on_the_release_side_is_not_an_inverted_bar() {
        // Castbound late in a Perfect Catch: holding only slows the fall to the left.
        let mut learner = ResponseLearner::new();
        feed_stretch(&mut learner, 0.0, (ReelDecision::Hold, 1.4));
        for round in 0..4 {
            feed_stretch(&mut learner, 1.0 + f64::from(round), (ReelDecision::Release, -1.5));
        }
        for round in 0..4 {
            feed_stretch(&mut learner, 10.0 + f64::from(round), (ReelDecision::Hold, -0.5));
        }
        let model = learner.model();
        assert!(model.release_accel < -1.0, "release still falls hard: {}", model.release_accel);
        assert!(model.hold_accel < 0.0 && model.hold_accel > model.release_accel, "{model:?}");
        assert_eq!(model.input_for(Push::Right), ReelDecision::Hold, "holding is still the push right");
    }

    #[test]
    fn resting_on_an_end_tells_the_direction() {
        let mut learner = ResponseLearner::new();
        let limits = Limits::for_width(0.3);
        for i in 0..40 {
            learner.observe(reading(f64::from(i) * 0.008, limits.lo, ReelDecision::Hold));
        }
        assert_eq!(learner.model().input_for(Push::Left), ReelDecision::Hold);
    }

    #[test]
    fn bounce_gives_the_restitution() {
        let mut learner = ResponseLearner::new();
        let limits = Limits::for_width(0.3);
        let hit = 0.1;
        for i in 0..30 {
            let t = f64::from(i) * 0.008;
            let x = if t < hit { limits.lo + 0.6 * (hit - t) } else { limits.lo + 0.24 * (t - hit) };
            learner.observe(reading(t, x, ReelDecision::Release));
        }
        assert!(learner.bounce_seen());
        assert!((learner.model().restitution - 0.4).abs() < 0.05, "{}", learner.model().restitution);
    }

    #[test]
    fn model_step_bounces_and_caps_speed() {
        let model = BarModel { hold_accel: 1.0, release_accel: -1.0, max_speed: Some(0.5), restitution: 0.5 };
        let mut state = BarState { x: 0.01, v: -2.0 };
        let bounced = model.step_within(&mut state, ReelDecision::Release, (0.05, Limits { lo: 0.0, hi: 1.0 }));
        assert!(bounced);
        assert_eq!(state.x, 0.0);
        assert!((state.v - 0.25).abs() < 1e-9);
    }
}
