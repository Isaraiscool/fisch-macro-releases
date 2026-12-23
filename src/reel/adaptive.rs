// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Adaptive reel controller. Each tick it predicts where the fish will stop,
//! picks an aim for the bar (fish, or a Noiseform zone shared with the fish;
//! the bar leaves the fish for a zone only as late as its travel time allows),
//! predicts the bar past the input latency with the learned bar model, and
//! pushes along a brake-in-time switching curve. An attack about to land on
//! the bar comes first: the bar moves clear of it, then goes back.

use std::collections::VecDeque;
use std::time::Instant;

/// Noiseform strikes that found the bar off the zone, counted over the whole run, so the reel's trace can be kept.
pub static MISSED_STRIKES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

use super::destination::LandingEstimator;
use super::hazard::{self, BarSpan, HazardTracker, Outcome, Room, Threat};
use super::note::{Falling, NoteTracker};
use super::damage::{Damage, Hit};
use super::route::Course;
use super::stakes::Stakes;
use super::response::{BarModel, BarReading, BarState, Limits, Push, ResponseLearner};
use super::{BeamSnapshot, BeamZone, HazardKind, MIN_PRESS_GAP, ReelController, ReelDecision, ReelOutput, ReelProfile, ReelSettings, ReelSnapshot, ReelStyle, Sample};

/// A longer gap between snapshots clears the motion history.
const MAX_GAP_S: f64 = 0.25;
/// A gap up to this long is a stall of the macro: the button stayed as it was, so the bar is followed through it
/// with the bar model and steered at once. A longer gap starts over from scratch.
const STALL_GAP_S: f64 = 1.5;
/// Step of the bar model when predicting.
const MODEL_STEP_S: f64 = 0.004;
/// How strongly a new bar reading corrects the predicted position and speed.
const OBSERVER_X_GAIN: f64 = 0.7;
const OBSERVER_V_GAIN: f64 = 0.5;
/// A reading unchanged for this long still corrects the prediction.
const OBSERVER_STILL_S: f64 = 0.05;
/// Input history kept for latency prediction.
const INPUT_HISTORY_S: f64 = 1.0;
/// Bar lead toward the landing point, as a share of half the bar width.
const LEAD_CALM: f64 = 0.3;
const LEAD_AGGRESSIVE: f64 = 0.5;
/// Dynamic with Perfect catch keeps a calm fish centred but leads a fast one, so the bar runs slightly ahead of it
/// and still covers it: no lead at the first fish speed (track widths per second), this share at the second. More
/// than this lost fish in the sim, and so did a longer lead without Perfect catch, which leads at any speed already.
const FAST_FISH: (f64, f64) = (0.12, 0.35);
const LEAD_FAST: f64 = 0.2;
/// Braking distance multiplier: above 1 brakes early.
const BRAKE_CALM: f64 = 1.25;
const BRAKE_AGGRESSIVE: f64 = 1.0;
/// The edge latch clears once the fish is this share of the margin back inside.
const EDGE_HYSTERESIS: f64 = 0.25;
/// Close to a track end and slow: just lean on the end.
const PIN_NEAR: f64 = 0.012;
const PIN_SPEED: f64 = 0.2;
/// A let-go lasts at least this long before the next press. Read from 1,950 saved reels (2026-12-21): after a
/// let-go of 12-25 ms the game missed the next press 43% of the time (the bar fell while held, often losing the
/// fish); after one of 40 ms or more it never did. A short press never lost its let-go (0 of 1,470).
pub(crate) const MIN_RELEASE_S: f64 = 0.04;
/// Longest tick counted when sizing the learning dwell.
const DWELL_TICK_CAP_S: f64 = 0.05;
/// After the first measurements, the dwell goes on only while the fish is
/// within this share of half the bar width from the bar centre.
const DWELL_SAFE: f64 = 0.4;
/// Even the first measurements yield once the fish is this far out.
const DWELL_LIMIT: f64 = 0.8;
/// Wanted overlap between the bar and the correct zone.
const ZONE_OVERLAP: f64 = 0.03;
/// Stay on the zone this long after the lasers appear.
const STRIKE_HOLD_S: f64 = 0.15;
/// Requiem: the shortest press and the shortest let-go. Two game frames, so the game sees both ends.
const REQUIEM_MIN_PULSE_S: f64 = 0.035;
/// Requiem clicks only while the fish is within this share of half the bar width from the bar centre.
const REQUIEM_SAFE: f64 = 0.35;
/// Zones that never strike are dropped after this long.
const ZONE_TIMEOUT_S: f64 = 4.0;
/// Seconds from the zones appearing to the strike, until a round is measured.
const DEFAULT_GAP_S: f64 = 2.0;
/// The shortest gap of this many last rounds predicts the next strike.
const GAP_ROUNDS: usize = 3;
/// The bar leaves the fish so as to be on the zone this long before the strike.
const LEAVE_MARGIN_S: f64 = 0.2;
/// A bar that flies through a far zone enters it this long before the strike, still moving.
const FLY_MARGIN_S: f64 = 0.1;
/// How far across the goal a flying bar aims, from the side nearest the fish: short of the far side, so it does not overshoot off the zone.
const FLY_DEPTH: f64 = 0.5;
/// When the leave time cannot be planned (bar physics not learned yet, or a move too long to plan), the bar
/// still stays with the fish as a player does, instead of parking on the zone for the whole round: it leaves
/// `FALLBACK_BASE_S` plus the distance to the zone at `FALLBACK_SPEED` before the expected strike, within
/// `FALLBACK_MIN_S..=FALLBACK_MAX_S`. A short move leaves late, a long one early.
const FALLBACK_BASE_S: f64 = 0.25;
/// A cautious bar speed in track widths per second (recorded moves ran 0.3 to 1.2).
const FALLBACK_SPEED: f64 = 0.5;
const FALLBACK_MIN_S: f64 = 0.3;
const FALLBACK_MAX_S: f64 = 1.3;

/// How long before the strike the bar leaves when the leave cannot be planned: from how far it is from the goal.
fn fallback_lead(bar: f64, goal: (f64, f64)) -> f64 {
    let distance = if bar < goal.0 { goal.0 - bar } else if bar > goal.1 { bar - goal.1 } else { 0.0 };
    (FALLBACK_BASE_S + distance / FALLBACK_SPEED).clamp(FALLBACK_MIN_S, FALLBACK_MAX_S)
}
/// The leave time is worked out for where either push would have the bar this
/// much later, so one more tick with the fish cannot make it late.
const LEAVE_LOOKAHEAD_S: f64 = 0.05;
/// The bar holds a goal when it is, and can stop, no further than this outside it.
const HOLD_SLACK: f64 = 0.01;
/// Route planning: step, horizon, least speed toward the end, switch slack.
const PLAN_STEP_S: f64 = 0.005;
const PLAN_HORIZON_S: f64 = 3.0;
const ROUTE_SLACK_S: f64 = 0.03;
/// Room kept between the bar and a hazard.
const HAZARD_CLEARANCE: f64 = 0.012;
/// A dodge starts this long before the bar would have to leave.
const DODGE_MARGIN_S: f64 = 0.15;
/// How far past a gap's near edge the bar may aim so it arrives sooner. The
/// shallowest one that is in time is used.
const DODGE_DEPTHS: [f64; 4] = [0.0, 0.06, 0.12, 0.2];
/// A hazard that lands this much sooner than the bar can be clear is not
/// dodged: before a dodge has begun, and once it is under way.
const DODGE_HOPE_S: f64 = 0.1;
const DODGE_COMMITTED_S: f64 = 0.2;
/// With Perfect catch on, a dodge is tried even when the bar can only clear the hit this late.
const PERFECT_CATCH_HOPE_S: f64 = 1.0;
/// The timed route through a boss's attacks overrules the usual steering once that would cost this much progress.
const ROUTE_WORTH: f64 = 0.05;
/// Game frame time assumed until it is measured.
const USUAL_FRAME_S: f64 = 1.0 / 60.0;
/// A shallower aim is taken only when it gets there this long before the impact.
const DODGE_SPARE_S: f64 = 0.05;
/// The fish counts as kept while it is within this share of half the bar
/// width from the bar centre.
const KEEP_SHARE: f64 = 0.9;
/// Half width of the target when no spot is clear of every hazard.
const LEAST_BAD_HALF: f64 = 0.01;
/// Pinion's Aria: a Note that lands within this many seconds is gone for while the bar can hold it and the fish together.
const NOTE_LEAD_S: f64 = 1.3;
/// How far inside the bar a Note's centre is kept, at most, and as a share of the bar width.
const NOTE_INSIDE: f64 = 0.02;
const NOTE_INSIDE_SHARE: f64 = 0.15;
/// A Note is caught together with the fish while the fish is within this share of half the bar width from the bar centre.
const NOTE_KEEP_SHARE: f64 = 1.0;
/// The bar leaves the fish for a Note alone so as to be on it this long before it lands.
const NOTE_SPARE_S: f64 = 0.15;
/// The fish is calm, so the bar may leave it for a Note alone, while its speed is below this (track widths a second).
const NOTE_CALM_SPEED: f64 = 0.3;
/// A Note alone is gone for only when the fish would be out of the bar for no longer than this.
const NOTE_AWAY_S: f64 = 1.5;
/// The budget for lone trips: it fills by this many seconds a second, holds this many at most, and drains by
/// the time the fish spends out of the bar. So the fish is out about 15 % of the time at most, on the cheapest trips.
const NOTE_BUDGET_RATE: f64 = 0.15;
const NOTE_BUDGET_MAX_S: f64 = 1.5;

/// How fast the fish is, from 0 (calm) to 1.
fn haste(speed: f64) -> f64 {
    let share = (speed.abs() - FAST_FISH.0) / (FAST_FISH.1 - FAST_FISH.0);
    if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 }
}

/// Where the bar centre should be now, how fast that point moves, and where
/// it will come to rest.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Aim {
    x: f64,
    v: f64,
    rest: f64,
}

/// Aim minus bar position, and bar speed relative to the aim.
#[derive(Debug, Clone, Copy)]
struct Offset {
    e: f64,
    v_rel: f64,
}

/// Push that reaches zero offset at zero relative speed soonest.
fn switch_push(model: &BarModel, offset: Offset, brake_gain: f64) -> Push {
    let brake_with = if offset.v_rel > 0.0 { Push::Left } else { Push::Right };
    let stop = offset.v_rel * offset.v_rel.abs() / (2.0 * model.strength(brake_with)) * brake_gain;
    if offset.e - stop > 0.0 { Push::Right } else { Push::Left }
}

/// Inputs sent, by time. Only changes are stored.
#[derive(Debug, Clone, Default)]
struct InputLog {
    changes: VecDeque<(f64, ReelDecision)>,
}

impl InputLog {
    fn record(&mut self, t: f64, input: ReelDecision) {
        if self.changes.back().is_none_or(|last| last.1 != input) {
            self.changes.push_back((t, input));
        }
        while self.changes.len() > 2 && self.changes[1].0 < t - INPUT_HISTORY_S {
            self.changes.pop_front();
        }
    }

    fn at(&self, t: f64) -> ReelDecision {
        let sent = self.changes.iter().rev().find(|change| change.0 <= t);
        sent.or(self.changes.front()).map_or(ReelDecision::Release, |change| change.1)
    }

    fn last_change(&self) -> f64 {
        self.changes.back().map_or(f64::NEG_INFINITY, |change| change.0)
    }
}

/// What the bar prediction needs this tick.
#[derive(Debug, Clone, Copy)]
struct Motion<'a> {
    model: BarModel,
    limits: Limits,
    latency: f64,
    inputs: &'a InputLog,
}

impl Motion<'_> {
    /// Runs the model over `span`, with each input arriving `latency` late.
    fn advance(&self, mut state: BarState, span: (f64, f64)) -> BarState {
        let mut t = span.0;
        while t < span.1 {
            let dt = (span.1 - t).min(MODEL_STEP_S);
            let input = self.inputs.at(t - self.latency);
            self.model.step_within(&mut state, input, (dt, self.limits));
            t += dt;
        }
        state
    }
}

/// Tracks bar position and speed: the model predicts, readings correct.
#[derive(Debug, Clone, Default)]
struct Observer {
    state: Option<BarState>,
    at: f64,
    seen: Option<Sample>,
}

impl Observer {
    fn update(&mut self, reading: Sample, motion: &Motion) -> BarState {
        let Some(previous) = self.state else {
            return self.restart(reading);
        };
        let mut state = motion.advance(previous, (self.at, reading.t));
        let seen = self.seen.unwrap_or(reading);
        let since = reading.t - seen.t;
        if since > 0.0 && (reading.x != seen.x || since >= OBSERVER_STILL_S) {
            let miss = reading.x - state.x;
            state.x += OBSERVER_X_GAIN * miss;
            state.v += OBSERVER_V_GAIN * miss / since;
            self.seen = Some(reading);
        }
        self.state = Some(state);
        self.at = reading.t;
        state
    }

    fn restart(&mut self, reading: Sample) -> BarState {
        let state = BarState { x: reading.x, v: 0.0 };
        *self = Self { state: Some(state), at: reading.t, seen: Some(reading) };
        state
    }
}

/// A warning that has gone for less than this has blinked, not gone: a missed read, not a new showing.
const BLINK_S: f64 = 0.3;
/// Zones missing for less than this, before the strike, are a missed read and not the end of the round.
const ZONES_GONE_S: f64 = 0.3;

/// When one warning image was shown, for telling this round's warning from one left over.
#[derive(Debug, Clone, Copy)]
struct Shown {
    id: u64,
    /// When it last appeared after being gone.
    since: f64,
    /// When it was last read as visible.
    last: f64,
}

/// Follows one Noiseform round: warning, zones, strike.
#[derive(Debug, Clone, Default)]
struct BeamTracker {
    warning: Option<u64>,
    shown: Vec<Shown>,
    /// When the last round ended: only a warning shown after it belongs to the next round.
    round_ended: Option<f64>,
    zones_since: Option<f64>,
    /// When the zones went missing before the strike, and the correct zone as last read.
    zones_gone: Option<f64>,
    last_zone: Option<(f64, f64)>,
    lasers_since: Option<f64>,
    /// The bar has left the fish for the zone and stays until the strike is over.
    committed: bool,
    /// Seconds from the zones appearing to the lasers, in the last rounds.
    gaps: VecDeque<f64>,
}

impl BeamTracker {
    /// Ends the round at `t`. The measured gaps and the warnings seen are kept.
    fn clear(&mut self, t: f64) {
        *self = Self { gaps: std::mem::take(&mut self.gaps), shown: std::mem::take(&mut self.shown), round_ended: Some(t), ..Self::default() };
    }

    /// Expected seconds from the zones appearing to the strike.
    fn gap(&self) -> f64 {
        self.gaps.iter().copied().min_by(f64::total_cmp).unwrap_or(DEFAULT_GAP_S)
    }

    /// Expected seconds from `t` to the strike, while zones are up.
    fn strike_in(&self, t: f64) -> Option<f64> {
        self.zones_since.map(|since| since + self.gap() - t)
    }

    /// Whether the bar goes to the zone now. `slack` is the time left before
    /// it has to leave, `None` when unknown. Once it has left it stays.
    fn leave(&mut self, slack: Option<f64>) -> bool {
        self.committed |= self.lasers_since.is_some() || slack.is_none_or(|slack| slack <= 0.0);
        self.committed
    }

    /// Notes the warnings read at `t`. A blink shorter than `BLINK_S` keeps its first showing.
    fn note_warnings(&mut self, t: f64, ids: &[u64]) {
        for &id in ids {
            match self.shown.iter_mut().find(|shown| shown.id == id) {
                Some(shown) if t - shown.last <= BLINK_S => shown.last = t,
                Some(shown) => *shown = Shown { id, since: t, last: t },
                None => self.shown.push(Shown { id, since: t, last: t }),
            }
        }
    }

    /// The warning of the coming round: the one on screen that was shown last, and after the last round ended.
    fn newest_warning(&self, t: f64, ids: &[u64]) -> Option<u64> {
        let after = self.round_ended.unwrap_or(f64::NEG_INFINITY);
        let fresh = self.shown.iter().filter(|shown| ids.contains(&shown.id) && shown.last == t && shown.since >= after);
        fresh.max_by(|a, b| a.since.total_cmp(&b.since)).map(|shown| shown.id)
    }

    /// Takes the newest warning on screen unless the one already picked was shown later: a picked
    /// warning that has just gone out of view still beats an older one that is in view.
    fn adopt_newest(&mut self, t: f64, ids: &[u64]) {
        let Some(newest) = self.newest_warning(t, ids) else { return };
        let since = |id: u64| self.shown.iter().find(|shown| shown.id == id).map(|shown| shown.since);
        let picked = self.warning.and_then(since).filter(|_| self.warning != Some(newest));
        if picked.is_none_or(|picked| since(newest).is_some_and(|new| new > picked)) {
            self.warning = Some(newest);
        }
    }

    /// The round's zones are not on screen at `t`. Returns true when the round is over.
    fn zones_missing(&mut self, t: f64) -> bool {
        if self.zones_since.is_none() {
            return false;
        }
        let gone = *self.zones_gone.get_or_insert(t);
        if self.lasers_since.is_some() || t - gone >= ZONES_GONE_S {
            self.clear(t);
            return true;
        }
        false
    }

    /// Returns the correct zone's (left, right) while the bar must be on it.
    fn update(&mut self, t: f64, beams: Option<&BeamSnapshot>) -> Option<(f64, f64)> {
        let empty = BeamSnapshot::default();
        let beams = beams.unwrap_or(&empty);
        self.note_warnings(t, &beams.warnings);
        if beams.zones.is_empty() {
            if self.zones_missing(t) || self.zones_since.is_none() {
                // Between rounds the coming round's warning is picked as it shows.
                self.adopt_newest(t, &beams.warnings);
                return None;
            }
            // A missed read of the zones: hold on to the zone last seen.
            return self.last_zone.filter(|_| self.lasers_since.is_none());
        }
        self.zones_gone = None;
        if self.zones_since.is_none() {
            self.adopt_newest(t, &beams.warnings);
            let symbols: Vec<u64> = beams.zones.iter().map(|zone| zone.symbol).collect();
            let matched = self.warning.is_some_and(|wanted| symbols.contains(&wanted));
            log::info!("Noiseform zones up: warning {:?}, zone symbols {symbols:?}, match {matched}", self.warning);
        }
        let since = *self.zones_since.get_or_insert(t);
        if beams.lasers && self.lasers_since.is_none() {
            self.lasers_since = Some(t);
            self.gaps.push_back(t - since);
            while self.gaps.len() > GAP_ROUNDS {
                self.gaps.pop_front();
            }
        }
        let struck = self.lasers_since.is_some_and(|fired| t - fired >= STRIKE_HOLD_S);
        if struck || t - since > ZONE_TIMEOUT_S {
            return None;
        }
        let wanted = self.warning?;
        let zone = beams.zones.iter().find(|zone| zone.symbol == wanted).and_then(zone_span);
        if zone.is_some() {
            self.last_zone = zone;
        }
        zone
    }
}

fn zone_span(zone: &BeamZone) -> Option<(f64, f64)> {
    let (left, width) = (f64::from(zone.x), f64::from(zone.width));
    let sane = left.is_finite() && width.is_finite() && width > 0.0 && width <= 1.0 && (-0.1..=1.1).contains(&left);
    sane.then_some((left, left + width))
}

/// Bar-centre range that keeps the bar on the zone, and the aim inside it.
#[derive(Debug, Clone, Copy)]
struct Goal {
    aim: f64,
    lo: f64,
    hi: f64,
}

/// Compares braking and reversing against bouncing off a track end.
#[derive(Debug, Clone, Copy)]
struct Planner {
    model: BarModel,
    limits: Limits,
    /// Braking distance multiplier of the push that follows the route.
    brake: f64,
}

impl Planner {
    /// Seconds until the bar centre is inside the goal. With `via`, the bar is
    /// first pushed into that track end and turns on the bounce.
    fn arrival(&self, start: BarState, goal: Goal, via: Option<Push>) -> f64 {
        self.time_to(start, goal, via, false)
    }

    /// True when the bar centre is at the goal and can brake to a stop there.
    fn holds(&self, state: BarState, goal: Goal) -> bool {
        let brake_with = if state.v > 0.0 { Push::Left } else { Push::Right };
        let stop = state.x + state.v * state.v.abs() / (2.0 * self.model.strength(brake_with));
        let near = goal.lo - HOLD_SLACK..=goal.hi + HOLD_SLACK;
        near.contains(&state.x) && near.contains(&stop)
    }

    /// `arrival`, or with `to_hold` the seconds until the bar holds the goal.
    fn time_to(&self, start: BarState, goal: Goal, via: Option<Push>, to_hold: bool) -> f64 {
        let mut state = start;
        let mut via = via;
        let mut t = 0.0;
        while t < PLAN_HORIZON_S {
            let offset = Offset { e: goal.aim - state.x, v_rel: state.v };
            let push = via.unwrap_or_else(|| switch_push(&self.model, offset, self.brake));
            let bounced = self.model.step_within(&mut state, self.model.input_for(push), (PLAN_STEP_S, self.limits));
            if bounced {
                via = None;
            }
            t += PLAN_STEP_S;
            let there = if to_hold { self.holds(state, goal) } else { (goal.lo..=goal.hi).contains(&state.x) };
            if via.is_none() && there {
                return t;
            }
        }
        PLAN_HORIZON_S
    }

    /// Seconds to the goal, straight there. The bar never goes by way of a bounce off a track end: in the game
    /// the bar can stick at the end, and a zone strike was missed that way (2026-12-19).
    fn soonest(&self, start: BarState, goal: Goal) -> f64 {
        if (goal.lo..=goal.hi).contains(&start.x) {
            return 0.0;
        }
        self.arrival(start, goal, None)
    }

    /// Seconds until the bar holds the goal, straight there.
    fn travel(&self, start: BarState, goal: Goal) -> f64 {
        if self.holds(start, goal) {
            return 0.0;
        }
        self.time_to(start, goal, None, true)
    }

    /// Seconds the bar can stay with the fish before it must leave to hold
    /// the goal `LEAVE_MARGIN_S` before a strike `strike_in` seconds away.
    /// Counts the travel from where the bar is and from where either push
    /// takes it next. `None` when the goal is out of the planning horizon.
    #[cfg(test)]
    fn leave_in(&self, start: BarState, goal: Goal, strike_in: f64) -> Option<f64> {
        self.leave_for(start, goal, strike_in, false)
    }

    /// `leave_in`, or with `fly` for a bar that only has to be inside the goal, still moving, `FLY_MARGIN_S`
    /// before the strike.
    fn leave_for(&self, start: BarState, goal: Goal, strike_in: f64, fly: bool) -> Option<f64> {
        let travel = |state: BarState| if fly { self.soonest(state, goal) } else { self.travel(state, goal) };
        let margin = if fly { FLY_MARGIN_S } else { LEAVE_MARGIN_S };
        let pushed = [Push::Left, Push::Right].map(|push| {
            let mut state = start;
            let mut t = 0.0;
            while t < LEAVE_LOOKAHEAD_S {
                self.model.step_within(&mut state, self.model.input_for(push), (PLAN_STEP_S, self.limits));
                t += PLAN_STEP_S;
            }
            t + travel(state)
        });
        let travel = pushed.into_iter().fold(travel(start), f64::max);
        (travel < PLAN_HORIZON_S).then_some(strike_in - travel - margin)
    }
}

/// One way out of the hazards: the gap to stand in and the time to get there.
#[derive(Debug, Clone, Copy)]
struct Escape {
    goal: Goal,
    need: f64,
    /// True when the gap still holds the fish (or the Noiseform zone).
    keeps: bool,
}

/// Picks where the bar goes to be clear of the hazards.
#[derive(Debug, Clone, Copy)]
struct Dodge {
    planner: Planner,
    room: Room,
    bar: BarState,
    /// Controller time the bar state is for.
    now: f64,
    /// Bar-centre range that keeps the fish (or the zone), and the aim in it.
    keep: Goal,
    /// The goal of the last tick's dodge.
    last: Option<Goal>,
}

impl Dodge {
    fn left(&self, threat: &Threat) -> f64 {
        threat.impact - self.now
    }

    /// True when the bar, where it is now, would be struck.
    fn on_bar(&self, threat: &Threat) -> bool {
        threat.lo - self.room.reach < self.bar.x && self.bar.x < threat.hi + self.room.reach
    }

    /// The goal for one gap and the seconds to reach it. From outside, the
    /// aim goes only as deep as it takes to be there by the deadline.
    fn way_in(&self, gap: (f64, f64), deadline: f64) -> (Goal, f64) {
        if (gap.0..=gap.1).contains(&self.bar.x) {
            return (Goal { aim: self.keep.aim.clamp(gap.0, gap.1), lo: gap.0, hi: gap.1 }, 0.0);
        }
        let (near, inward) = if self.bar.x < gap.0 { (gap.0, 1.0) } else { (gap.1, -1.0) };
        let mut best = (Goal { aim: near, lo: gap.0, hi: gap.1 }, f64::INFINITY);
        for depth in DODGE_DEPTHS {
            let goal = Goal { aim: near + inward * depth.min(gap.1 - gap.0), ..best.0 };
            let need = self.planner.soonest(self.bar, goal);
            if need < best.1 {
                best = (goal, need);
            }
            if need + DODGE_SPARE_S <= deadline {
                break;
            }
        }
        best
    }

    /// Ranks an escape: in time and keeping the fish, then in time, then the
    /// soonest. The gap of the last tick wins a near tie.
    fn rank(&self, escape: &Escape, deadline: f64) -> (u8, f64) {
        let in_time = escape.need <= deadline;
        let class = if in_time && escape.keeps { 0 } else if in_time { 1 } else { 2 };
        let same = self.last.is_some_and(|last| escape.goal.lo <= last.hi && escape.goal.hi >= last.lo);
        (class, if same { escape.need - ROUTE_SLACK_S } else { escape.need })
    }

    /// The best escape from the threats: into a gap, or with no gap to where
    /// the bar covers the least of them.
    fn escape(&self, threats: &[Threat]) -> Escape {
        let deadline = threats.iter().filter(|threat| self.on_bar(threat)).map(|threat| self.left(threat));
        let deadline = deadline.fold(f64::INFINITY, f64::min);
        let spans: Vec<(f64, f64)> = threats.iter().map(|threat| (threat.lo, threat.hi)).collect();
        let gaps = hazard::gaps(self.room, &spans);
        let whole = gaps.iter().map(|gap| (*gap, false));
        let kept = gaps.iter().map(|gap| ((gap.0.max(self.keep.lo), gap.1.min(self.keep.hi)), true));
        let ways = whole.chain(kept).filter(|(gap, _)| gap.0 <= gap.1).map(|(gap, keeps)| {
            let (goal, need) = self.way_in(gap, deadline);
            Escape { goal, need, keeps }
        });
        let best = ways.min_by(|a, b| {
            let (a, b) = (self.rank(a, deadline), self.rank(b, deadline));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        best.unwrap_or_else(|| {
            let centre = hazard::least_overlap(self.room, &spans, self.keep.aim);
            let goal = Goal { aim: centre, lo: centre - LEAST_BAD_HALF, hi: centre + LEAST_BAD_HALF };
            Escape { goal, need: self.planner.soonest(self.bar, goal), keeps: false }
        })
    }

    /// The escape worth making, and the seconds to the first impact it is
    /// from. A threat that lands on the bar more than `hope` seconds before
    /// the bar can be clear is a lost cause. The most hopeless one is left
    /// out and the rest tried again, so the bar neither leaves the fish for
    /// nothing nor misses what it can still avoid. `None` when nothing is
    /// left to avoid.
    fn worthwhile(&self, threats: &[Threat], hope: f64) -> Option<(Escape, f64)> {
        let mut live = threats.to_vec();
        while !live.is_empty() {
            let escape = self.escape(&live);
            let lost = |threat: &&Threat| self.on_bar(threat) && self.left(threat) + hope < escape.need;
            let depth = |threat: &Threat| ((threat.lo + threat.hi) / 2.0 - self.bar.x).abs();
            let order = |a: &Threat, b: &Threat| self.left(a).total_cmp(&self.left(b)).then(depth(a).total_cmp(&depth(b)));
            let Some(worst) = live.iter().filter(lost).copied().min_by(order) else {
                let soonest = live.iter().map(|threat| self.left(threat)).fold(f64::INFINITY, f64::min);
                return Some((escape, soonest));
            };
            live.retain(|threat| *threat != worst);
        }
        None
    }
}

/// One validated snapshot, in f64.
#[derive(Debug, Clone, Copy)]
struct Scene {
    t: f64,
    fish: f64,
    bar: f64,
    width: f64,
    limits: Limits,
    held: ReelDecision,
}

pub struct AdaptiveController {
    settings: ReelSettings,
    epoch: Option<Instant>,
    last_t: Option<f64>,
    landing: LandingEstimator,
    learner: ResponseLearner,
    observer: Observer,
    inputs: InputLog,
    edge: Option<Push>,
    beams: BeamTracker,
    hazards: HazardTracker,
    /// What losing the fish costs in this catch.
    stakes: Stakes,
    /// What a hit by each attack costs. Kept across catches.
    damage: Damage,
    /// The goal of the dodge under way.
    dodging: Option<Goal>,
    /// A let-go glitch was logged in this catch.
    glitched: bool,
    /// When the button last went down. Kept across catches, for the Requiem click cap.
    last_press: Option<Instant>,
    /// The Requiem rod is equipped: click on the fish for its progress per press and let-go.
    requiem: bool,
    /// Requiem clicking was logged in this catch.
    requiem_logged: bool,
    /// The equipped rod's profile: its Perfect catch and which attacks are dodged. Kept across catches.
    profile: ReelProfile,
    /// Pinion's Aria's falling Notes.
    notes: NoteTracker,
    /// The Note the bar is going for.
    chasing: Option<Chase>,
    /// Seconds the fish may still spend out of the bar on a lone trip to a Note. It fills slowly and drains while the fish is out.
    note_budget: f64,
}

/// The Note the bar is going for.
#[derive(Debug, Clone, Copy)]
struct Chase {
    /// Where the Note lands.
    x: f64,
    /// The bar is leaving the fish for it.
    alone: bool,
    /// The bar's left and right edges as last read, for the log when the Note lands.
    bar: (f64, f64),
}

impl AdaptiveController {
    pub fn new(settings: ReelSettings) -> Self {
        Self {
            settings,
            epoch: None,
            last_t: None,
            landing: LandingEstimator::new(),
            learner: ResponseLearner::new(),
            observer: Observer::default(),
            inputs: InputLog::default(),
            edge: None,
            beams: BeamTracker::default(),
            hazards: HazardTracker::default(),
            stakes: Stakes::default(),
            damage: Damage::default(),
            dodging: None,
            glitched: false,
            last_press: None,
            requiem: false,
            requiem_logged: false,
            profile: ReelProfile::default(),
            notes: NoteTracker::default(),
            chasing: None,
            note_budget: NOTE_BUDGET_MAX_S,
        }
    }

    /// The bar physics learned so far in this catch.
    pub(crate) fn model(&self) -> BarModel {
        self.learner.model()
    }

    /// True once both inputs' accelerations have been measured.
    #[cfg(test)]
    pub(crate) fn learned(&self) -> bool {
        self.learner.learned()
    }

    /// What a hit is counted as now, in percent.
    #[cfg(test)]
    pub(crate) fn hit_cost(&self, kind: HazardKind) -> f64 {
        self.damage.cost(kind)
    }

    /// True once the bar has left the fish for the zone of this round.
    #[cfg(test)]
    pub(crate) fn on_zone(&self) -> bool {
        self.beams.committed
    }

    /// True once a bounce off a track end has been measured.
    #[cfg(test)]
    pub(crate) fn bounce_seen(&self) -> bool {
        self.learner.bounce_seen()
    }

    /// Perfect catch as the rod profile has it, else as the config has it.
    fn perfect_catch(&self) -> bool {
        self.profile.perfect_catch.unwrap_or(self.settings.perfect_catch)
    }

    fn aggressiveness(&self) -> f64 {
        let value = f64::from(self.settings.aggressiveness);
        if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
    }

    fn latency(&self) -> f64 {
        f64::from(self.settings.latency_ms) / 1000.0
    }

    fn brake(&self) -> f64 {
        BRAKE_CALM + (BRAKE_AGGRESSIVE - BRAKE_CALM) * self.aggressiveness()
    }

    fn scene(&mut self, snapshot: &ReelSnapshot) -> Option<Scene> {
        let fish = f64::from(snapshot.fish);
        let bar = f64::from(snapshot.bar_center);
        let width = f64::from(snapshot.bar_width);
        let on_track = |x: f64| x.is_finite() && (-0.05..=1.05).contains(&x);
        if !on_track(fish) || !on_track(bar) || !width.is_finite() || width <= 0.0 || width > 1.0 {
            return None;
        }
        let epoch = *self.epoch.get_or_insert(snapshot.at);
        Some(Scene {
            t: snapshot.at.saturating_duration_since(epoch).as_secs_f64(),
            fish: fish.clamp(0.0, 1.0),
            bar: bar.clamp(0.0, 1.0),
            width,
            limits: Limits::for_width(width),
            held: if snapshot.holding { ReelDecision::Hold } else { ReelDecision::Release },
        })
    }

    /// Seconds since the last snapshot, or `None` when the history is unusable. After a stall the fish and
    /// learning history is dropped, but the bar is still followed: the button stayed as it was all along.
    fn tick(&mut self, t: f64) -> Option<f64> {
        let previous = self.last_t.replace(t);
        let Some(previous) = previous else { return Some(0.0) };
        let dt = t - previous;
        if dt > MAX_GAP_S && dt <= STALL_GAP_S {
            log::debug!("Reel: no reading for {dt:.2} s; the bar is followed through the gap");
            self.glitch("no reading for a moment; the bar was followed through the gap");
            self.forget_history();
            return Some(dt);
        }
        (dt > 0.0 && dt <= MAX_GAP_S).then_some(dt)
    }

    /// Drops the fish and learning history and the plans under way, but keeps the bar track and the inputs sent.
    fn forget_history(&mut self) {
        self.landing = LandingEstimator::new();
        self.learner.forget_motion();
        self.dodging = None;
    }

    /// Logs the first glitch of a catch.
    fn glitch(&mut self, what: &str) {
        if !self.glitched {
            self.glitched = true;
            log::warn!("Reel: {what}");
        }
    }

    fn forget_motion(&mut self) {
        self.forget_history();
        self.observer = Observer::default();
        self.inputs = InputLog::default();
        self.edge = None;
    }

    /// Fish within the edge margin of a track end latches the bar onto that end.
    fn latch_edge(&mut self, scene: &Scene) {
        let margin = f64::from(self.settings.edge_margin).clamp(0.0, 0.5).min(scene.width / 2.0);
        let release = margin * (1.0 + EDGE_HYSTERESIS);
        self.edge = match self.edge {
            Some(Push::Left) if scene.fish <= release => Some(Push::Left),
            Some(Push::Right) if scene.fish >= 1.0 - release => Some(Push::Right),
            _ if scene.fish < margin => Some(Push::Left),
            _ if scene.fish > 1.0 - margin => Some(Push::Right),
            _ => None,
        };
    }

    /// Lead toward the landing point, but only as far as keeps the fish inside.
    fn fish_aim(&mut self, scene: &Scene, landing: Aim) -> Aim {
        self.latch_edge(scene);
        let precise = self.settings.style == ReelStyle::Precise || self.perfect_catch();
        let lead = match (self.settings.style, precise) {
            (ReelStyle::Precise, _) => 0.0,
            (ReelStyle::Dynamic, true) => LEAD_FAST * haste(landing.v),
            (ReelStyle::Dynamic, false) => LEAD_CALM + (LEAD_AGGRESSIVE - LEAD_CALM) * self.aggressiveness(),
        };
        let reach = scene.width / 2.0 * lead;
        let led = landing.x.clamp(scene.fish - reach, scene.fish + reach);
        let wanted = match self.edge {
            Some(Push::Left) => scene.limits.lo,
            Some(Push::Right) => scene.limits.hi,
            None => led,
        };
        let x = wanted.clamp(scene.limits.lo, scene.limits.hi);
        let follows_fish = self.edge.is_none() && x == led && led != landing.x;
        let rest = if self.edge.is_some() || precise { x } else { landing.x.clamp(scene.limits.lo, scene.limits.hi) };
        Aim { x, v: if follows_fish { landing.v } else { 0.0 }, rest }
    }

    fn track_push(&self, aim: Aim, bar: BarState, limits: Limits) -> Push {
        let slow = bar.v.abs() < PIN_SPEED;
        if slow && aim.x <= limits.lo && bar.x - limits.lo < PIN_NEAR {
            return Push::Left;
        }
        if slow && aim.x >= limits.hi && limits.hi - bar.x < PIN_NEAR {
            return Push::Right;
        }
        let brake = self.brake();
        let model = self.model();
        let chase = switch_push(&model, Offset { e: aim.x - bar.x, v_rel: bar.v - aim.v }, brake);
        let settle = switch_push(&model, Offset { e: aim.rest - bar.x, v_rel: bar.v }, brake);
        let heading = if bar.v > 0.0 { Push::Right } else { Push::Left };
        // The aim stops at its rest point: never carry more speed toward it
        // than can be braked away by then.
        if chase == heading && settle != heading && (aim.rest - bar.x) * bar.v > 0.0 { settle } else { chase }
    }

    /// Bar-centre range that overlaps the zone, with the aim as near the fish
    /// aim as that range allows (split when possible, else stick to the zone).
    fn zone_goal(scene: &Scene, zone: (f64, f64), fish_aim: Aim, fly: bool) -> Goal {
        let half = scene.width / 2.0;
        let overlap = ZONE_OVERLAP.min(0.4 * (zone.1 - zone.0)).min(0.4 * scene.width);
        let lo = (zone.0 - half + overlap).clamp(scene.limits.lo, scene.limits.hi);
        let hi = (zone.1 + half - overlap).clamp(lo, scene.limits.hi);
        let aim = fish_aim.x.clamp(lo, hi);
        // With `fly`, a zone away from the fish is flown through: the bar heads past its near side, so it is still
        // moving when the strike lands, and comes back to the fish after it instead of braking and waiting on the
        // zone. Only once a strike gap is measured: on a guessed gap an early strike finds the bar not there yet.
        let aim = if !fly || aim == fish_aim.x {
            aim
        } else if fish_aim.x < lo {
            lo + (hi - lo) * FLY_DEPTH
        } else {
            hi - (hi - lo) * FLY_DEPTH
        };
        Goal { aim, lo, hi }
    }

    /// Whether the bar goes for the zone goal this tick. Until it has to leave
    /// it stays with the fish, unless the goal also holds the fish aim. While
    /// the bar physics are not learned yet, or when the move is too long to
    /// plan, it leaves `fallback_lead` before the expected strike. With a
    /// hazard about (`calm` false) it leaves at once, as a dodge can take the
    /// bar anywhere.
    fn zone_due(&mut self, scene: &Scene, goal: Goal, fish_aim: Aim, (bar, calm): (BarState, bool)) -> bool {
        let planner = Planner { model: self.model(), limits: scene.limits, brake: self.brake() };
        let timed = calm && self.learner.learned();
        // The bar state is one latency ahead of the snapshot.
        let strike_in = self.beams.strike_in(scene.t + self.latency());
        let fly = goal.aim != fish_aim.x;
        let planned = strike_in.filter(|_| timed).and_then(|strike_in| planner.leave_for(bar, goal, strike_in, fly));
        // With a hazard about a dodge can take the bar anywhere, so it still leaves at once then.
        let slack = planned.or_else(|| strike_in.filter(|_| calm).map(|strike_in| strike_in - fallback_lead(bar.x, (goal.lo, goal.hi))));
        self.beams.leave(slack) || goal.aim == fish_aim.x
    }

    /// Bar-centre range that keeps the fish inside the bar, aimed at the fish aim.
    fn fish_goal(scene: &Scene, fish_aim: Aim) -> Goal {
        let reach = scene.width / 2.0 * KEEP_SHARE;
        let lo = (scene.fish - reach).clamp(scene.limits.lo, scene.limits.hi);
        let hi = (scene.fish + reach).clamp(lo, scene.limits.hi);
        Goal { aim: fish_aim.x.clamp(lo, hi), lo, hi }
    }

    /// Reads the hazards, logs the ones that just ended and returns the rest that the rod profile dodges.
    /// Every attack is still followed, so the log tells hits from misses whether it was dodged or not.
    fn threats(&mut self, scene: &Scene, snapshot: &ReelSnapshot) -> Vec<Threat> {
        let half = scene.width / 2.0;
        let bar = BarSpan { t: scene.t, lo: scene.bar - half, hi: scene.bar + half };
        let update = self.hazards.update(bar, &snapshot.hazards);
        let hits = update.outcomes.iter().filter(|outcome| outcome.hit);
        let hits: Vec<Hit> = hits.filter_map(|o| Some(Hit { kind: o.kind, impact: o.impact?, square: o.square })).collect();
        for (kind, lost) in self.damage.update(scene.t, snapshot.progress, &hits) {
            log::info!("{} took {lost:.1} % progress a hit, now counted as {:.1} %", kind.label(), self.damage.cost(kind));
        }
        for Outcome { kind, at, hit, .. } in update.outcomes {
            let missed = if self.profile.attacks.dodges(kind) { "dodged" } else { "missed the bar" };
            log::info!("{} at {at:.2}: {}", kind.label(), if hit { "hit" } else { missed });
        }
        let attacks = self.profile.attacks;
        update.threats.into_iter().filter(|threat| attacks.dodges(threat.kind)).collect()
    }

    /// Where to go to be clear of the threats, once the bar has to leave now
    /// to make it. `keep` is where the bar would like to be otherwise.
    fn dodge_goal(&mut self, threats: &[Threat], keep: Goal, ahead: (BarState, Limits)) -> Option<Goal> {
        let (bar, limits) = ahead;
        let planner = Planner { model: self.model(), limits, brake: 1.0 };
        // The low limit is half the bar width.
        let room = Room { lo: limits.lo, hi: limits.hi, reach: limits.lo + HAZARD_CLEARANCE };
        let now = self.last_t.unwrap_or(0.0) + self.latency();
        let dodge = Dodge { planner, room, bar, now, keep, last: self.dodging };
        let hope = match (self.perfect_catch(), self.dodging.is_some()) {
            (true, _) => PERFECT_CATCH_HOPE_S,
            (false, true) => DODGE_COMMITTED_S,
            (false, false) => DODGE_HOPE_S,
        };
        let due = dodge.worthwhile(threats, hope).filter(|(escape, soonest)| *soonest <= escape.need + DODGE_MARGIN_S);
        self.dodging = due.map(|(escape, _)| escape.goal);
        self.dodging
    }

    /// The push that gets the bar through a boss's attacks, when the usual push would cost progress. Between the
    /// attacks the usual steering keeps the fish.
    fn route_push(&self, threats: &[Threat], (keep, drift): (Goal, (f64, f64)), usual: Push, (bar, limits): (BarState, Limits)) -> Option<Push> {
        let now = self.last_t.unwrap_or(0.0) + self.latency();
        let frame_s = self.learner.frame_time().unwrap_or(USUAL_FRAME_S).min(0.1);
        // The low limit is half the bar width.
        let course = Course { model: self.model(), limits, half: limits.lo, threats, keep: (keep.lo, keep.hi), drift, now, frame_s, fish_out: self.stakes.fish_out(), damage: &self.damage };
        let costs = course.costs(bar)?;
        let best = costs.best();
        (costs.of(usual) > costs.of(best) + ROUTE_WORTH).then_some(best)
    }

    /// Off the goal: go straight, or use the bounce when that arrives sooner.
    fn goal_push(&mut self, goal: Goal, fish_aim: Aim, ahead: (BarState, Limits)) -> Push {
        let (bar, limits) = ahead;
        let split = goal.aim == fish_aim.x;
        let rest = fish_aim.rest.clamp(goal.lo, goal.hi);
        let aim = Aim { x: goal.aim, v: if split { fish_aim.v } else { 0.0 }, rest };
        self.track_push(aim, bar, limits)
    }

    /// Until both responses are settled, keep each input long enough to measure
    /// it. After the first measurements this yields whenever the fish is not
    /// safely inside the bar, during zone rounds and during a dodge.
    fn dwell(&self, scene: &Scene, wanted: ReelDecision, dt: f64) -> ReelDecision {
        let off_centre = (scene.fish - scene.bar).abs() / (scene.width / 2.0);
        let safe = off_centre < DWELL_SAFE && self.beams.zones_since.is_none();
        let measuring = !self.learner.settled() && (safe || (!self.learner.learned() && off_centre < DWELL_LIMIT));
        let chasing_alone = self.chasing.is_some_and(|chase| chase.alone);
        if !measuring || self.dodging.is_some() || chasing_alone || wanted == scene.held {
            return wanted;
        }
        let needed = ResponseLearner::sample_time(self.latency()) + dt.min(DWELL_TICK_CAP_S);
        if scene.t - self.inputs.last_change() < needed { scene.held } else { wanted }
    }

    /// Keeps the button up until it has been up `MIN_RELEASE_S`, so the game sees the next press.
    fn hold_steady(&self, t: f64, held: ReelDecision, wanted: ReelDecision) -> ReelDecision {
        let too_soon = t - self.inputs.last_change() < MIN_RELEASE_S;
        if held == ReelDecision::Release && wanted == ReelDecision::Hold && too_soon { held } else { wanted }
    }

    /// Requiem: keeps presses at least `MIN_PRESS_GAP` apart, as its passive snaps the line on spammed input.
    fn cap_clicks(&mut self, at: Instant, held: ReelDecision, wanted: ReelDecision) -> ReelDecision {
        if wanted == ReelDecision::Hold && held == ReelDecision::Release {
            if self.last_press.is_some_and(|last| at.saturating_duration_since(last) < MIN_PRESS_GAP) {
                return ReelDecision::Release;
            }
            self.last_press = Some(at);
        }
        wanted
    }

    /// Requiem: every press and let-go with the fish on the bar adds progress. While the fish is well inside,
    /// the button is pressed at every click slot and let go before the next one. How long it stays down
    /// follows what steering wants, so the bar still follows the fish.
    fn requiem_click(&mut self, scene: &Scene, steer: ReelDecision) -> ReelDecision {
        let off_centre = (scene.fish - scene.bar).abs() / (scene.width / 2.0);
        if off_centre >= REQUIEM_SAFE {
            return steer;
        }
        if !self.requiem_logged {
            self.requiem_logged = true;
            log::info!("Reel: Requiem clicking on the fish");
        }
        let since_change = scene.t - self.inputs.last_change();
        let gap = MIN_PRESS_GAP.as_secs_f64();
        match scene.held {
            // Down: let go once steering is done with the push, and always in time for the next slot.
            ReelDecision::Hold => {
                let pressed_long_enough = since_change >= REQUIEM_MIN_PULSE_S;
                let must_go = since_change >= gap - REQUIEM_MIN_PULSE_S;
                if pressed_long_enough && (steer == ReelDecision::Release || must_go) {
                    ReelDecision::Release
                } else {
                    ReelDecision::Hold
                }
            }
            // Up: press at the next slot, once the let-go has been seen.
            ReelDecision::Release if since_change >= REQUIEM_MIN_PULSE_S => ReelDecision::Hold,
            ReelDecision::Release => ReelDecision::Release,
        }
    }

    /// Pinion's Aria: where the bar goes to catch the Note that lands next, or `None` to stay with the fish.
    /// A Note the bar can hold together with the fish is gone for once it lands within `NOTE_LEAD_S`. A Note
    /// only the bar alone can reach is gone for in Resonance (the fish follows the bar then), or when the fish
    /// is calm and the trip is short enough for the fish-out budget. The bar then leaves just in time to be on
    /// it `NOTE_SPARE_S` before it lands, because losing the fish costs more than missing a Note. Once gone
    /// for, a Note is kept until it lands, unless the fish stops being calm while the bar is away from it, or
    /// another Note lands sooner.
    fn note_goal(&mut self, scene: &Scene, snapshot: &ReelSnapshot, aims: (Aim, Aim), (bar, dt): (BarState, f64)) -> Option<Goal> {
        let (fish_aim, landing) = aims;
        let falling = self.notes.update(scene.t, &snapshot.notes);
        let half = scene.width / 2.0;
        let out = (scene.fish - scene.bar).abs() > half;
        let fill = NOTE_BUDGET_RATE * dt - if out { dt } else { 0.0 };
        self.note_budget = (self.note_budget + fill).clamp(0.0, NOTE_BUDGET_MAX_S);
        let edges = (scene.bar - half, scene.bar + half);
        let chased = self.chasing.and_then(|chase| falling.iter().find(|note| note.x == chase.x).copied());
        if let (Some(chase), None) = (self.chasing, chased) {
            let under = (chase.bar.0..=chase.bar.1).contains(&chase.x);
            log::debug!("Note at {:.3} landed with the bar {}", chase.x, if under { "under it" } else { "off it" });
            self.chasing = None;
        }
        // The Note that lands next. The one gone for counts as landing now once its fall is no longer measured.
        let land_in = |note: &Falling| note.land_in.or_else(|| chased.filter(|chased| chased.x == note.x).map(|_| 0.0));
        let timed = falling.iter().filter_map(|note| Some((*note, land_in(note)?)));
        let (note, land_in) = timed.min_by(|a, b| a.1.total_cmp(&b.1))?;
        let goal = self.note_plan(scene, note, (fish_aim, landing), (bar, snapshot.resonance), land_in);
        let Some((goal, alone)) = goal else {
            if self.chasing.take().is_some() {
                log::debug!("Note at {:.3}: left for the fish", note.x);
            }
            return None;
        };
        if chased.is_none_or(|chased| chased.x != note.x) {
            let how = if snapshot.resonance { "in Resonance" } else if alone { "alone" } else { "with the fish" };
            log::debug!("Note at {:.3}: lands in {land_in:.2} s, bar to {:.3}..{:.3}, {how}", note.x, goal.lo, goal.hi);
        }
        log::debug!(target: crate::applog::TRACE_TARGET, "note x {:.3} lands in {land_in:.2} s, goal {:.3}..{:.3}, alone {alone}", note.x, goal.lo, goal.hi);
        self.chasing = Some(Chase { x: note.x, alone, bar: edges });
        Some(goal)
    }

    /// The goal for one Note and whether it leaves the fish, when the Note is worth going for now.
    fn note_plan(&self, scene: &Scene, note: Falling, aims: (Aim, Aim), (bar, resonance): (BarState, bool), land_in: f64) -> Option<(Goal, bool)> {
        let (fish_aim, landing) = aims;
        let half = scene.width / 2.0;
        let (lo_limit, hi_limit) = (scene.limits.lo, scene.limits.hi);
        let inside = NOTE_INSIDE.min(NOTE_INSIDE_SHARE * scene.width);
        let note_lo = (note.x - half + inside).clamp(lo_limit, hi_limit);
        let note_hi = (note.x + half - inside).clamp(note_lo, hi_limit);
        let reach = half * NOTE_KEEP_SHARE;
        let (lo, hi) = (note_lo.max(scene.fish - reach), note_hi.min(scene.fish + reach));
        let chasing = self.chasing.filter(|chase| chase.x == note.x);
        if lo <= hi {
            let goal = Goal { aim: fish_aim.x.clamp(lo, hi), lo, hi };
            return (chasing.is_some() || land_in <= NOTE_LEAD_S).then_some((goal, false));
        }
        let goal = Goal { aim: fish_aim.x.clamp(note_lo, note_hi), lo: note_lo, hi: note_hi };
        let planner = Planner { model: self.model(), limits: scene.limits, brake: 1.0 };
        let calm = landing.v.abs() < NOTE_CALM_SPEED;
        // The fish is out of the bar for about the way back from the Note, twice, and the wait on it.
        let fish_lo = (scene.fish - reach).clamp(lo_limit, hi_limit);
        let fish_hi = (scene.fish + reach).clamp(fish_lo, hi_limit);
        let back = Goal { aim: scene.fish.clamp(fish_lo, fish_hi), lo: fish_lo, hi: fish_hi };
        let away = 2.0 * planner.soonest(BarState { x: goal.aim, v: 0.0 }, back) + NOTE_SPARE_S;
        let short = away <= self.note_budget.min(NOTE_AWAY_S);
        let allowed = resonance || (calm && (short || chasing.is_some_and(|chase| chase.alone)));
        if !allowed {
            return None;
        }
        let need = planner.soonest(bar, goal);
        let lead = if resonance { NOTE_LEAD_S.max(need + NOTE_SPARE_S) } else { need + NOTE_SPARE_S };
        let due = chasing.is_some_and(|chase| chase.alone) || land_in <= lead;
        // A Note the bar cannot reach in time is not worth leaving the fish for.
        let reachable = resonance || need <= land_in + DODGE_SPARE_S;
        (due && reachable).then_some((goal, true))
    }

    fn landing_aim(&mut self, scene: &Scene, known: Option<f32>) -> Aim {
        let landing = self.landing.update(Sample { t: scene.t, x: scene.fish }, self.latency());
        let known = known.map(f64::from).filter(|x| x.is_finite());
        let x = known.map_or(landing.destination, |x| x.clamp(0.0, 1.0));
        Aim { x, v: landing.velocity, rest: x }
    }

    fn bar_ahead(&mut self, scene: &Scene) -> BarState {
        let sample = Sample { t: scene.t, x: scene.bar };
        let latency = self.latency();
        self.learner.observe(BarReading { sample, input: scene.held, limits: scene.limits, latency });
        let motion = Motion { model: self.learner.model(), limits: scene.limits, latency, inputs: &self.inputs };
        let now = self.observer.update(sample, &motion);
        motion.advance(now, (scene.t, scene.t + latency))
    }
}

fn idle(fish: f32) -> ReelOutput {
    let at = if fish.is_finite() { fish.clamp(0.0, 1.0) } else { 0.5 };
    ReelOutput { decision: ReelDecision::Release, destination: at, aim: at }
}

impl ReelController for AdaptiveController {
    fn bars_lost(&mut self) {
        self.forget_motion();
    }

    fn reset(&mut self) {
        // The strike timing is the game's, not this catch's: it is kept.
        let gaps = std::mem::take(&mut self.beams.gaps);
        let damage = std::mem::take(&mut self.damage).new_catch();
        let (last_press, requiem, profile) = (self.last_press, self.requiem, self.profile);
        *self = Self::new(self.settings);
        self.beams.gaps = gaps;
        self.damage = damage;
        self.last_press = last_press;
        self.requiem = requiem;
        self.profile = profile;
    }

    fn set_requiem(&mut self, on: bool) {
        if on != self.requiem {
            log::info!("Reel: Requiem clicking {}", if on { "on" } else { "off" });
        }
        self.requiem = on;
    }

    fn set_rod_profile(&mut self, profile: ReelProfile) {
        self.profile = profile;
    }

    fn decide(&mut self, snapshot: &ReelSnapshot) -> ReelOutput {
        let Some(scene) = self.scene(snapshot) else {
            self.glitch("let go for a tick, a reel reading was off the track");
            return idle(snapshot.fish);
        };
        let Some(dt) = self.tick(scene.t) else {
            self.glitch("let go for a tick, a gap between reel readings");
            self.forget_motion();
            return idle(snapshot.fish);
        };
        self.inputs.record(scene.t, scene.held);
        let landing = self.landing_aim(&scene, snapshot.known_destination);
        let bar = self.bar_ahead(&scene);
        let fish_aim = self.fish_aim(&scene, landing);
        let zone = self.beams.update(scene.t, snapshot.beams.as_ref());
        if self.beams.lasers_since == Some(scene.t) {
            let half = scene.width / 2.0;
            let place = match zone {
                Some((left, right)) if scene.bar + half >= left && scene.bar - half <= right => "on the zone",
                Some(_) => "off the zone",
                None => "with no zone to aim for",
            };
            log::info!("Noiseform strike: bar {place}");
            if place != "on the zone" {
                MISSED_STRIKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let fly = !self.beams.gaps.is_empty();
        let zone_goal = zone.map(|zone| Self::zone_goal(&scene, zone, fish_aim, fly));
        self.stakes.update(scene.t, snapshot.progress, (scene.fish - scene.bar).abs() <= scene.width / 2.0);
        let threats = self.threats(&scene, snapshot);
        let zone_goal = zone_goal.filter(|goal| self.zone_due(&scene, *goal, fish_aim, (bar, threats.is_empty())));
        let ahead = (bar, scene.limits);
        let keep = zone_goal.unwrap_or_else(|| Self::fish_goal(&scene, fish_aim));
        let boss = threats.iter().any(|threat| threat.kind != HazardKind::Star);
        let dodge = if threats.is_empty() || boss {
            self.dodging = None;
            None
        } else {
            self.dodge_goal(&threats, keep, ahead)
        };
        // On the way into a gap the bar heads for the dodge aim, not the fish.
        let entering = dodge.filter(|goal| !(goal.lo..=goal.hi).contains(&bar.x));
        let lead = entering.map_or(fish_aim, |goal| Aim { x: goal.aim, v: 0.0, rest: goal.aim });
        // Pinion's Aria's Notes come after a dodge and a Noiseform zone. The tracker reads them every tick.
        let note_goal = self.note_goal(&scene, snapshot, (fish_aim, landing), (bar, dt)).filter(|_| dodge.is_none() && zone_goal.is_none());
        let (aim, push) = match dodge.or(zone_goal).or(note_goal) {
            Some(goal) => (goal.aim, self.goal_push(goal, lead, ahead)),
            None => (fish_aim.x, self.track_push(fish_aim, bar, scene.limits)),
        };
        // The fish moves on while the bar dodges; a Noiseform zone stands still.
        let drift = if zone_goal.is_some() { (0.0, 0.0) } else { (landing.v, landing.x - scene.fish) };
        let route = if boss { self.route_push(&threats, (keep, drift), push, ahead) } else { None };
        if route.is_some() {
            self.dodging = Some(Goal { aim: bar.x, lo: bar.x, hi: bar.x });
        }
        let push = route.unwrap_or(push);
        let decision = self.dwell(&scene, self.model().input_for(push), dt);
        let calm = zone_goal.is_none() && dodge.is_none() && !boss && note_goal.is_none();
        let requiem = self.requiem;
        let decision = if requiem && calm { self.requiem_click(&scene, decision) } else { decision };
        let decision = if requiem { self.cap_clicks(snapshot.at, scene.held, decision) } else { decision };
        let decision = self.hold_steady(scene.t, scene.held, decision);
        self.inputs.record(scene.t, decision);
        ReelOutput { decision, destination: landing.x as f32, aim: aim as f32 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reel::{Hazard, HazardKind};
    use std::time::Duration;

    const SETTINGS: ReelSettings = ReelSettings { style: ReelStyle::Dynamic, perfect_catch: false, aggressiveness: 0.5, latency_ms: 40, edge_margin: 0.10 };

    fn snapshot(at: Instant, fish: f32) -> ReelSnapshot {
        ReelSnapshot {
            progress: None,
            at,
            fish,
            bar_center: 0.5,
            bar_width: 0.3,
            holding: false,
            known_destination: None,
            beams: None,
            hazards: Vec::new(),
            notes: Vec::new(),
            resonance: false,
        }
    }

    #[test]
    fn the_unplanned_leave_is_earlier_the_further_the_zone_is() {
        let on = fallback_lead(0.6, (0.55, 0.65));
        let near = fallback_lead(0.5, (0.55, 0.65));
        let far = fallback_lead(0.0, (0.55, 0.65));
        assert!((on - FALLBACK_MIN_S).abs() < 1e-9, "already on the zone: the shortest lead");
        assert!(near > on && far > near, "{on} {near} {far}");
        assert!((far - FALLBACK_MAX_S).abs() < 1e-9, "across the track: the longest lead");
    }

    #[test]
    fn known_destination_overrides_the_estimate() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let start = Instant::now();
        let mut output = idle(0.0);
        for i in 0..30 {
            let mut snap = snapshot(start + Duration::from_millis(8 * i), 0.4 + 0.002 * i as f32);
            snap.known_destination = Some(0.9);
            output = controller.decide(&snap);
        }
        assert_eq!(output.destination, 0.9);
        assert!(output.aim > 0.45 && output.aim <= 0.85);
    }

    #[test]
    fn gap_or_garbage_releases() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let start = Instant::now();
        controller.decide(&snapshot(start, 0.9));
        let same_time = controller.decide(&snapshot(start, 0.9));
        assert_eq!(same_time.decision, ReelDecision::Release);
        let late = controller.decide(&snapshot(start + Duration::from_secs(2), 0.9));
        assert_eq!(late.decision, ReelDecision::Release);
        for bad in [f32::NAN, f32::INFINITY, -3.0, 7.0] {
            let output = controller.decide(&snapshot(start + Duration::from_secs(3), bad));
            assert_eq!(output.decision, ReelDecision::Release);
            assert!(output.destination.is_finite() && output.aim.is_finite());
        }
        let mut zero_width = snapshot(start + Duration::from_secs(4), 0.5);
        zero_width.bar_width = 0.0;
        assert_eq!(controller.decide(&zero_width).decision, ReelDecision::Release);
    }

    /// A stall of the macro (no reading for 0.4 s, the button left up) does not throw the bar track away: the
    /// first reading after it is steered at once. Before, the controller let go for that tick and started over.
    #[test]
    fn after_a_stall_the_bar_is_steered_at_once() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let start = Instant::now();
        for i in 0..25 {
            let mut snap = snapshot(start + Duration::from_millis(8 * i), 0.6);
            snap.bar_center = 0.5;
            controller.decide(&snap);
        }
        // 0.4 s later the bar, left to fall, is well below the fish.
        let mut after = snapshot(start + Duration::from_millis(8 * 24 + 400), 0.6);
        after.bar_center = 0.38;
        assert_eq!(controller.decide(&after).decision, ReelDecision::Hold);
        assert!(controller.observer.state.is_some(), "the bar is still followed");
        // A gap too long to be a stall still starts over.
        let late = snapshot(start + Duration::from_secs(3), 0.6);
        assert_eq!(controller.decide(&late).decision, ReelDecision::Release);
    }

    #[test]
    fn a_let_go_lasts_at_least_forty_ms_before_the_next_press() {
        let mut controller = AdaptiveController::new(SETTINGS);
        controller.inputs.record(1.0, ReelDecision::Hold);
        controller.inputs.record(1.008, ReelDecision::Release);
        // A press 8 ms after the let-go would be missed by the game: the button stays up.
        assert_eq!(controller.hold_steady(1.016, ReelDecision::Release, ReelDecision::Hold), ReelDecision::Release);
        assert_eq!(controller.hold_steady(1.040, ReelDecision::Release, ReelDecision::Hold), ReelDecision::Release);
        assert_eq!(controller.hold_steady(1.048, ReelDecision::Release, ReelDecision::Hold), ReelDecision::Hold);
        // A short press may be let go at once: the game never missed that.
        controller.inputs.record(1.056, ReelDecision::Hold);
        assert_eq!(controller.hold_steady(1.064, ReelDecision::Hold, ReelDecision::Release), ReelDecision::Release);
    }

    #[test]
    fn no_let_go_is_shorter_than_forty_ms() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let start = Instant::now();
        let mut last: Option<(u64, ReelDecision)> = None;
        let mut held = false;
        for i in 0..600u64 {
            let mut snap = snapshot(start + Duration::from_millis(8 * i), 0.5 + 0.3 * (i as f32 * 0.05).sin());
            snap.bar_center = 0.5 + 0.01 * ((i % 7) as f32 - 3.0);
            snap.holding = held;
            let decision = controller.decide(&snap).decision;
            held = decision == ReelDecision::Hold;
            if last.is_none_or(|(_, was)| was != decision) {
                if let Some((at, ReelDecision::Release)) = last {
                    assert!(8 * (i - at) >= 40, "pressed {} ms after a let-go at tick {i}", 8 * (i - at));
                }
                last = Some((i, decision));
            }
        }
    }

    #[test]
    fn edge_latch_does_not_flip_flop() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let limits = Limits::for_width(0.3);
        let mut scene = Scene { t: 0.0, fish: 0.09, bar: 0.5, width: 0.3, limits, held: ReelDecision::Release };
        let mut changes = 0;
        let mut latched = None;
        for i in 0..400 {
            scene.fish = 0.10 + 0.012 * (f64::from(i) * 0.7).sin();
            controller.fish_aim(&scene, Aim { x: scene.fish, v: 0.0, rest: scene.fish });
            if i > 0 && controller.edge != latched {
                changes += 1;
            }
            latched = controller.edge;
        }
        assert!(changes <= 1, "latch changed {changes} times");
        assert_eq!(latched, Some(Push::Left));
        scene.fish = 0.2;
        assert_eq!(controller.fish_aim(&scene, Aim { x: 0.2, v: 0.0, rest: 0.2 }).x, 0.2);
    }

    #[test]
    fn a_goal_across_the_track_is_reached_straight_not_by_a_bounce() {
        let mut controller = AdaptiveController::new(SETTINGS);
        let goal = Goal { aim: 0.7, lo: 0.6, hi: 0.8 };
        // Racing left, away from the goal: the push is right (brake and turn), never left into the track end.
        let racing_left = BarState { x: 0.2, v: -0.7 };
        let fish = Aim { x: 0.5, v: 0.0, rest: 0.5 };
        assert_eq!(controller.goal_push(goal, fish, (racing_left, Limits::for_width(0.3))), Push::Right);
    }

    #[test]
    fn zone_goal_splits_or_sticks() {
        let limits = Limits::for_width(0.3);
        let scene = Scene { t: 0.0, fish: 0.5, bar: 0.5, width: 0.3, limits, held: ReelDecision::Release };
        let near = AdaptiveController::zone_goal(&scene, (0.55, 0.67), Aim { x: 0.5, v: 0.0, rest: 0.5 }, true);
        assert_eq!(near.aim, 0.5);
        let far = AdaptiveController::zone_goal(&scene, (0.8, 0.92), Aim { x: 0.3, v: 0.0, rest: 0.3 }, true);
        let waits = AdaptiveController::zone_goal(&scene, (0.8, 0.92), Aim { x: 0.3, v: 0.0, rest: 0.3 }, false);
        assert!((waits.aim - waits.lo).abs() < 1e-9, "with no gap measured the bar waits on the near side: {waits:?}");
        // A far zone is flown through: the aim is halfway across the goal, not its side nearest the fish.
        assert!((far.lo - (0.8 - 0.15 + ZONE_OVERLAP)).abs() < 1e-9, "{far:?}");
        assert!((far.aim - (far.lo + (far.hi - far.lo) * FLY_DEPTH)).abs() < 1e-9, "{far:?}");
    }

    #[test]
    fn beam_tracker_matches_the_warning_and_lets_go_after_the_strike() {
        let zones = vec![
            BeamZone { x: 0.1, width: 0.12, symbol: 1 },
            BeamZone { x: 0.4, width: 0.12, symbol: 2 },
            BeamZone { x: 0.7, width: 0.12, symbol: 3 },
        ];
        let mut tracker = BeamTracker::default();
        let warning = BeamSnapshot { warnings: vec![2], zones: Vec::new(), lasers: false };
        assert_eq!(tracker.update(0.0, Some(&warning)), None);
        let mut up = BeamSnapshot { warnings: Vec::new(), zones, lasers: false };
        let span = tracker.update(0.9, Some(&up)).expect("zone");
        assert!((span.0 - 0.4).abs() < 1e-6);
        up.lasers = true;
        assert!(tracker.update(2.9, Some(&up)).is_some());
        assert_eq!(tracker.update(2.91 + STRIKE_HOLD_S, Some(&up)), None);
        let unknown = BeamSnapshot { warnings: vec![9], ..up.clone() };
        let mut fresh = BeamTracker::default();
        assert_eq!(fresh.update(0.0, Some(&unknown)), None);
    }

    #[test]
    fn given_an_old_warning_still_visible_when_a_new_one_shows_then_the_new_one_picks_the_zone() {
        let zones = vec![BeamZone { x: 0.1, width: 0.12, symbol: 1 }, BeamZone { x: 0.6, width: 0.12, symbol: 3 }];
        let mut tracker = BeamTracker::default();
        // Warning 1 is left over from an earlier round; warning 3 is this round's.
        tracker.update(0.0, Some(&BeamSnapshot { warnings: vec![1], zones: Vec::new(), lasers: false }));
        tracker.update(0.1, Some(&BeamSnapshot { warnings: vec![1, 3], zones: Vec::new(), lasers: false }));
        let span = tracker.update(1.0, Some(&BeamSnapshot { warnings: vec![1, 3], zones, lasers: false })).expect("zone");
        assert!((span.0 - 0.6).abs() < 1e-6);
    }

    #[test]
    fn given_the_warning_blinks_off_for_a_tick_when_the_zones_come_then_it_is_still_known() {
        let zones = vec![BeamZone { x: 0.4, width: 0.12, symbol: 2 }, BeamZone { x: 0.7, width: 0.12, symbol: 5 }];
        let mut tracker = BeamTracker::default();
        tracker.update(0.0, Some(&BeamSnapshot { warnings: vec![2], zones: Vec::new(), lasers: false }));
        tracker.update(0.5, None);
        let span = tracker.update(0.9, Some(&BeamSnapshot { warnings: Vec::new(), zones, lasers: false })).expect("zone");
        assert!((span.0 - 0.4).abs() < 1e-6);
    }

    #[test]
    fn given_a_warning_left_after_its_round_when_the_next_round_shows_another_then_that_one_counts() {
        let zones = vec![BeamZone { x: 0.1, width: 0.12, symbol: 1 }, BeamZone { x: 0.6, width: 0.12, symbol: 3 }];
        let mut tracker = BeamTracker::default();
        tracker.update(0.0, Some(&BeamSnapshot { warnings: vec![1], zones: Vec::new(), lasers: false }));
        let up = BeamSnapshot { warnings: vec![1], zones: zones.clone(), lasers: false };
        assert!(tracker.update(0.9, Some(&up)).is_some_and(|span| (span.0 - 0.1).abs() < 1e-6));
        // The round ends with warning 1 still on screen; the next round shows warning 3.
        tracker.update(3.5, Some(&BeamSnapshot { warnings: vec![1], zones: Vec::new(), lasers: false }));
        tracker.update(6.0, Some(&BeamSnapshot { warnings: vec![1, 3], zones: Vec::new(), lasers: false }));
        let span = tracker.update(6.9, Some(&BeamSnapshot { warnings: vec![1, 3], zones, lasers: false })).expect("zone");
        assert!((span.0 - 0.6).abs() < 1e-6);
    }

    #[test]
    fn given_a_read_blip_when_an_old_and_a_new_warning_come_back_then_the_new_one_is_kept() {
        let zones = vec![BeamZone { x: 0.1, width: 0.12, symbol: 1 }, BeamZone { x: 0.6, width: 0.12, symbol: 3 }];
        let mut tracker = BeamTracker::default();
        tracker.update(0.0, Some(&BeamSnapshot { warnings: vec![1], zones: Vec::new(), lasers: false }));
        tracker.update(0.1, Some(&BeamSnapshot { warnings: vec![1, 3], zones: Vec::new(), lasers: false }));
        tracker.update(0.12, None);
        tracker.update(0.14, Some(&BeamSnapshot { warnings: vec![1, 3], zones: Vec::new(), lasers: false }));
        let span = tracker.update(1.0, Some(&BeamSnapshot { warnings: vec![1, 3], zones, lasers: false })).expect("zone");
        assert!((span.0 - 0.6).abs() < 1e-6);
    }

    #[test]
    fn given_the_zones_blink_off_before_the_strike_when_they_return_then_the_round_goes_on() {
        let zones = vec![BeamZone { x: 0.4, width: 0.12, symbol: 2 }];
        let up = BeamSnapshot { warnings: Vec::new(), zones, lasers: false };
        let mut tracker = BeamTracker::default();
        tracker.update(0.0, Some(&BeamSnapshot { warnings: vec![2], zones: Vec::new(), lasers: false }));
        assert!(tracker.update(0.9, Some(&up)).is_some());
        assert!(tracker.update(1.0, None).is_some(), "the zone last seen is held through a missed read");
        assert!(tracker.update(1.1, Some(&up)).is_some());
        assert_eq!(tracker.zones_since, Some(0.9), "still the same round");
        // Gone for longer than a blink before any strike: the round is over.
        tracker.update(1.2, None);
        assert_eq!(tracker.update(1.6, None), None);
        assert_eq!(tracker.zones_since, None);
    }

    #[test]
    fn beam_tracker_learns_the_gap_and_stays_on_the_zone_once_it_has_left() {
        let zones = vec![BeamZone { x: 0.4, width: 0.12, symbol: 2 }];
        let warning = BeamSnapshot { warnings: vec![2], zones: Vec::new(), lasers: false };
        let up = BeamSnapshot { warnings: Vec::new(), zones, lasers: false };
        let fired = BeamSnapshot { lasers: true, ..up.clone() };
        let mut tracker = BeamTracker::default();
        assert_eq!(tracker.strike_in(0.0), None);
        tracker.update(0.0, Some(&warning));
        assert!(tracker.update(0.9, Some(&up)).is_some());
        assert!((tracker.strike_in(1.9).expect("zones up") - (DEFAULT_GAP_S - 1.0)).abs() < 1e-9);
        assert!(!tracker.leave(Some(0.5)));
        assert!(tracker.leave(Some(0.0)));
        assert!(tracker.leave(Some(5.0)), "left once, it stays");
        // The strike is 0.6 s late: the zone is still returned and still held.
        assert!(tracker.update(3.4, Some(&up)).is_some() && tracker.committed);
        assert!(tracker.update(3.5, Some(&fired)).is_some());
        assert_eq!(tracker.update(3.51 + STRIKE_HOLD_S, Some(&fired)), None);
        tracker.update(3.8, Some(&warning));
        assert!(!tracker.committed);
        assert!((tracker.gap() - 2.6).abs() < 1e-9);
        // A shorter gap is the one expected from then on, also in the next catch.
        tracker.update(10.0, Some(&up));
        assert!(!tracker.leave(Some(0.1)));
        assert!(tracker.update(11.7, Some(&fired)).is_some() && tracker.leave(Some(0.1)), "lasers: on the zone now");
        tracker.update(12.0, None);
        assert!((tracker.gap() - 1.7).abs() < 1e-9);
        // Only the last rounds count.
        for round in 0..GAP_ROUNDS {
            let t = 20.0 + 5.0 * round as f64;
            tracker.update(t, Some(&up));
            tracker.update(t + 2.1, Some(&fired));
            tracker.update(t + 3.0, Some(&warning));
        }
        assert!((tracker.gap() - 2.1).abs() < 1e-9);
        // With no travel estimate the bar leaves at once.
        tracker.update(40.0, Some(&up));
        assert!(tracker.leave(None));
    }

    #[test]
    fn the_bar_leaves_for_a_far_zone_at_strike_minus_travel_minus_the_margin() {
        let model = BarModel { hold_accel: 1.0, release_accel: -1.0, max_speed: Some(0.8), restitution: 0.5 };
        let planner = Planner { model, limits: Limits::for_width(0.3), brake: 1.0 };
        let goal = Goal { aim: 0.68, lo: 0.68, hi: 0.85 };
        let at_fish = BarState { x: 0.2, v: 0.0 };
        // 0.48 of track at unit acceleration: speed up for half, brake for half,
        // less the end of the braking, which is within the hold slack.
        let travel = planner.travel(at_fish, goal);
        let expected = 2.0 * 0.48f64.sqrt() - (2.0 * HOLD_SLACK).sqrt();
        assert!((travel - expected).abs() < 0.03, "travel {travel}, expected {expected}");
        let strike_in = 2.0;
        let leave_in = planner.leave_in(at_fish, goal, strike_in).expect("in reach");
        let exact = strike_in - travel - LEAVE_MARGIN_S;
        // One more tick of pushing away is allowed for, so it is a little sooner.
        assert!(leave_in <= exact && leave_in > exact - 3.0 * LEAVE_LOOKAHEAD_S, "leave in {leave_in}, exact {exact}");
        let later = planner.leave_in(at_fish, goal, strike_in + 0.5).expect("in reach");
        assert!((later - leave_in - 0.5).abs() < 1e-9);
        // Holding the goal already, the bar can wait until the margin.
        let on_zone = planner.leave_in(BarState { x: 0.75, v: 0.0 }, goal, strike_in).expect("in reach");
        assert!(on_zone <= strike_in - LEAVE_MARGIN_S && on_zone > strike_in - LEAVE_MARGIN_S - 3.0 * LEAVE_LOOKAHEAD_S);
        // Inside the goal but about to fly out of it is not holding it.
        assert!(!planner.holds(BarState { x: 0.7, v: -0.6 }, goal));
        assert!(planner.travel(BarState { x: 0.7, v: -0.6 }, goal) > 0.5);
    }

    /// A 0.3 wide bar at `bar` with unit acceleration, wanting to stay in `keep`.
    fn dodge(bar: BarState, keep: Goal) -> Dodge {
        let limits = Limits::for_width(0.3);
        let model = BarModel { hold_accel: 1.0, release_accel: -1.0, max_speed: Some(0.8), restitution: 0.5 };
        let room = Room { lo: limits.lo, hi: limits.hi, reach: 0.15 + HAZARD_CLEARANCE };
        Dodge { planner: Planner { model, limits, brake: 1.0 }, room, bar, now: 0.0, keep, last: None }
    }

    fn star_at(centre: f64, impact: f64) -> Threat {
        Threat { kind: HazardKind::Star, lo: centre - 0.025, hi: centre + 0.025, impact }
    }

    const AT_REST: BarState = BarState { x: 0.5, v: 0.0 };

    #[test]
    fn the_safe_spot_is_on_the_side_that_keeps_the_fish() {
        let threats = [star_at(0.5, 1.2)];
        let fish_right = dodge(AT_REST, Goal { aim: 0.56, lo: 0.425, hi: 0.695 });
        let (escape, soonest) = fish_right.worthwhile(&threats, DODGE_HOPE_S).expect("escape");
        assert!(escape.keeps && escape.goal.lo > 0.5, "{escape:?}");
        assert!((escape.goal.lo - (0.525 + 0.15 + HAZARD_CLEARANCE)).abs() < 1e-9);
        assert!(escape.need < soonest && (soonest - 1.2).abs() < 1e-9);
        let fish_left = dodge(AT_REST, Goal { aim: 0.44, lo: 0.305, hi: 0.575 });
        let (escape, _) = fish_left.worthwhile(&threats, DODGE_HOPE_S).expect("escape");
        assert!(escape.keeps && escape.goal.hi < 0.5, "{escape:?}");
        // A fish under the star cannot be kept: the nearer clear side is taken.
        let off_left = dodge(BarState { x: 0.45, v: 0.0 }, Goal { aim: 0.5, lo: 0.49, hi: 0.51 });
        let (escape, _) = off_left.worthwhile(&[star_at(0.5, 1.2)], DODGE_HOPE_S).expect("escape");
        assert!(!escape.keeps && escape.goal.hi < 0.45, "{escape:?}");
    }

    #[test]
    fn a_bar_already_clear_needs_no_time_and_aims_as_near_the_fish_as_is_safe() {
        let clear = dodge(BarState { x: 0.25, v: 0.0 }, Goal { aim: 0.5, lo: 0.4, hi: 0.6 });
        let (escape, _) = clear.worthwhile(&[star_at(0.5, 0.4)], DODGE_HOPE_S).expect("escape");
        assert_eq!(escape.need, 0.0);
        assert!((escape.goal.aim - (0.475 - 0.15 - HAZARD_CLEARANCE)).abs() < 1e-9, "{escape:?}");
    }

    #[test]
    fn a_star_that_cannot_be_escaped_in_time_is_not_dodged() {
        let keep = Goal { aim: 0.5, lo: 0.4, hi: 0.6 };
        assert!(dodge(AT_REST, keep).worthwhile(&[star_at(0.5, 0.3)], DODGE_HOPE_S).is_none());
        assert!(
            dodge(AT_REST, keep).worthwhile(&[star_at(0.5, 0.3)], PERFECT_CATCH_HOPE_S).is_some(),
            "perfect catch tries the dodge anyway"
        );
        // Already moving fast enough, the same star is escaped.
        let moving = dodge(BarState { x: 0.5, v: 0.6 }, keep);
        let (escape, _) = moving.worthwhile(&[star_at(0.5, 0.3)], DODGE_HOPE_S).expect("escape");
        assert!(escape.goal.lo > 0.5 && escape.need <= 0.3 + DODGE_HOPE_S, "{escape:?}");
    }

    #[test]
    fn with_two_stars_on_the_bar_the_one_that_can_be_avoided_is() {
        let keep = Goal { aim: 0.5, lo: 0.4, hi: 0.6 };
        let threats = [star_at(0.36, 0.35), star_at(0.64, 0.35)];
        let (escape, _) = dodge(AT_REST, keep).worthwhile(&threats, DODGE_HOPE_S).expect("escape");
        let clear_of_right = 0.64 - 0.025 - 0.15 - HAZARD_CLEARANCE;
        assert!((escape.goal.hi - clear_of_right).abs() < 1e-9, "{escape:?}");
    }

    #[test]
    fn with_no_safe_spot_the_bar_goes_where_it_covers_the_least() {
        let keep = Goal { aim: 0.5, lo: 0.4, hi: 0.6 };
        let wall: Vec<Threat> = (0..5).map(|i| star_at(0.075 + 0.2 * f64::from(i), 2.0)).collect();
        let (escape, _) = dodge(AT_REST, keep).worthwhile(&wall, DODGE_HOPE_S).expect("escape");
        let centre = escape.goal.aim;
        let covered: f64 = wall.iter().map(|star| ((centre + 0.15).min(star.hi) - (centre - 0.15).max(star.lo)).max(0.0)).sum();
        assert!(covered < 0.05 + 1e-9, "covers {covered} at {centre}");
        assert!(!escape.keeps && (0.15..=0.85).contains(&centre));
    }

    #[test]
    fn a_hazard_makes_the_controller_leave_and_none_changes_nothing() {
        let start = Instant::now();
        let run = |hazards: Vec<Hazard>| {
            let mut controller = AdaptiveController::new(SETTINGS);
            let mut output = idle(0.5);
            for i in 0..12 {
                let mut snap = snapshot(start + Duration::from_millis(8 * i), 0.5);
                snap.bar_width = 0.1;
                snap.hazards = hazards.clone();
                output = controller.decide(&snap);
            }
            (output, controller.dodging)
        };
        let (calm, dodging) = run(Vec::new());
        assert!(dodging.is_none());
        assert_eq!(calm.aim, 0.5);
        let star = Hazard { x: 0.475, width: 0.05, eta: Some(0.5), kind: HazardKind::Star };
        let (output, dodging) = run(vec![star]);
        let goal = dodging.expect("dodging");
        assert!(goal.hi < 0.475 - 0.05 || goal.lo > 0.525 + 0.05, "{goal:?}");
        assert!((output.aim - 0.5).abs() > 0.05);
    }
}
