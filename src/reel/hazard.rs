// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Attacks on the reel bar. Follows each warned spot to its impact, says
//! whether the bar was on it, and finds where the bar can stand clear.

use super::{Hazard, HazardKind};

/// Two readings this close along the track are the same spot.
const SAME_SPOT: f64 = 0.004;
/// Two impact estimates this close in time are the same attack.
const SAME_IMPACT_S: f64 = 0.2;
/// The bar stays off a spot this long around its estimated impact, and a
/// touch inside that window counts as a hit.
pub(super) const LINGER_S: f64 = 0.08;
/// The bar this close in time to the impact says whether it was hit squarely.
const SQUARE_S: f64 = 0.03;
/// A settled attack is forgotten once it has not been read for this long.
const FORGET_S: f64 = 0.3;
/// Most attacks followed at once.
const MAX_TRACKED: usize = 32;
/// A longer time to impact is not believed.
const MAX_ETA_S: f64 = 10.0;

/// The bar as read at controller time `t`.
#[derive(Debug, Clone, Copy)]
pub(super) struct BarSpan {
    pub t: f64,
    pub lo: f64,
    pub hi: f64,
}

/// An attack that has not struck yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Threat {
    pub kind: HazardKind,
    pub lo: f64,
    pub hi: f64,
    /// Controller time of the impact.
    pub impact: f64,
}

/// How one attack ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Outcome {
    pub kind: HazardKind,
    /// Centre of the struck spot.
    pub at: f64,
    pub hit: bool,
    /// The bar covered the middle of the spot at the impact.
    pub square: bool,
    /// Controller time of the impact, when it was known.
    pub impact: Option<f64>,
}

/// What one tick's readings mean.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Update {
    pub threats: Vec<Threat>,
    pub outcomes: Vec<Outcome>,
}

/// One validated reading.
#[derive(Debug, Clone, Copy)]
struct Reading {
    kind: HazardKind,
    lo: f64,
    hi: f64,
    eta: Option<f64>,
}

impl Reading {
    fn of(hazard: &Hazard) -> Option<Self> {
        let (lo, width) = (f64::from(hazard.x), f64::from(hazard.width));
        let sane = lo.is_finite() && width.is_finite() && width > 0.0 && width <= 1.0 && (-0.1..=1.1).contains(&lo);
        let eta = hazard.eta.map(f64::from);
        let timed = eta.is_none_or(|eta| eta.is_finite() && (0.0..=MAX_ETA_S).contains(&eta));
        (sane && timed).then_some(Self { kind: hazard.kind, lo, hi: lo + width, eta })
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    kind: HazardKind,
    lo: f64,
    hi: f64,
    /// `None` while the time to impact is unknown.
    impact: Option<f64>,
    seen: f64,
    touched: bool,
    square: bool,
    settled: bool,
}

impl Entry {
    /// How well a reading fits this attack: smaller is better, `None` is no fit.
    fn fit(&self, t: f64, reading: Reading) -> Option<f64> {
        if self.kind != reading.kind || (self.lo - reading.lo).abs() > SAME_SPOT {
            return None;
        }
        match (self.impact, reading.eta) {
            // A landed star may read "now" for a while: that is still this attack.
            (Some(_), Some(eta)) if self.settled => (eta <= LINGER_S).then_some(0.0),
            (Some(impact), Some(eta)) => Some((impact - (t + eta)).abs()).filter(|apart| *apart < SAME_IMPACT_S),
            (None, None) => Some(0.0),
            _ => None,
        }
    }

    /// Notes a touch near the impact and settles the attack once it is over.
    fn judge(&mut self, bar: BarSpan) -> Option<Outcome> {
        if self.settled {
            return None;
        }
        let over = bar.lo < self.hi && bar.hi > self.lo;
        let ended = match self.impact {
            Some(impact) => {
                self.touched |= over && (bar.t - impact).abs() <= LINGER_S;
                let middle = (self.lo + self.hi) / 2.0;
                if (bar.t - impact).abs() <= SQUARE_S {
                    self.square = bar.lo <= middle && bar.hi >= middle;
                }
                bar.t > impact + LINGER_S
            }
            None if self.seen == bar.t => {
                self.touched = over;
                false
            }
            None => true,
        };
        self.settled = ended;
        ended.then_some(Outcome { kind: self.kind, at: (self.lo + self.hi) / 2.0, hit: self.touched, square: self.square, impact: self.impact })
    }
}

/// Follows every attack from its first reading to its impact.
#[derive(Debug, Clone, Default)]
pub(super) struct HazardTracker {
    entries: Vec<Entry>,
}

impl HazardTracker {
    pub fn update(&mut self, bar: BarSpan, hazards: &[Hazard]) -> Update {
        let mut taken = vec![false; self.entries.len()];
        for reading in hazards.iter().filter_map(Reading::of) {
            self.take(bar.t, reading, &mut taken);
        }
        let outcomes = self.entries.iter_mut().filter_map(|entry| entry.judge(bar)).collect();
        self.entries.retain(|entry| !entry.settled || bar.t - entry.seen <= FORGET_S);
        let pending = self.entries.iter().filter(|entry| !entry.settled);
        let threats = pending.map(|e| Threat { kind: e.kind, lo: e.lo, hi: e.hi, impact: e.impact.unwrap_or(bar.t) }).collect();
        Update { threats, outcomes }
    }

    /// Adds the reading to the attack it belongs to, or starts a new one.
    fn take(&mut self, t: f64, reading: Reading, taken: &mut Vec<bool>) {
        let fits = self.entries.iter().enumerate().filter(|(i, _)| !taken[*i]);
        let best = fits.filter_map(|(i, entry)| Some((i, entry.fit(t, reading)?))).min_by(|a, b| a.1.total_cmp(&b.1));
        let impact = reading.eta.map(|eta| t + eta);
        match best {
            Some((i, _)) => {
                taken[i] = true;
                let entry = &mut self.entries[i];
                entry.seen = t;
                // Close to the impact the estimate stands, so a star that
                // keeps reading "now" cannot push its own impact back.
                let fixed = entry.settled || entry.impact.is_some_and(|at| t >= at - LINGER_S);
                if !fixed {
                    entry.impact = impact;
                }
            }
            None if self.entries.len() < MAX_TRACKED => {
                taken.push(true);
                let Reading { kind, lo, hi, .. } = reading;
                self.entries.push(Entry { kind, lo, hi, impact, seen: t, touched: false, square: false, settled: false });
            }
            None => {}
        }
    }
}

/// Where the bar centre may go: the track limits and the bar's half width
/// plus the clearance kept from a hazard.
#[derive(Debug, Clone, Copy)]
pub(super) struct Room {
    pub lo: f64,
    pub hi: f64,
    pub reach: f64,
}

/// Bar-centre ranges that keep the bar clear of every span, left to right.
pub(super) fn gaps(room: Room, spans: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut blocked: Vec<(f64, f64)> = spans.iter().map(|span| (span.0 - room.reach, span.1 + room.reach)).collect();
    blocked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut free = Vec::new();
    let mut from = room.lo;
    for (lo, hi) in blocked {
        if from > room.hi {
            break;
        }
        if lo > from {
            free.push((from, lo.min(room.hi)));
        }
        from = from.max(hi);
    }
    if from <= room.hi {
        free.push((from, room.hi));
    }
    free
}

/// Track length the bar covers of the spans when centred on `centre`.
fn covered(room: Room, spans: &[(f64, f64)], centre: f64) -> f64 {
    let (left, right) = (centre - room.reach, centre + room.reach);
    spans.iter().map(|span| (right.min(span.1) - left.max(span.0)).max(0.0)).sum()
}

/// With no clear spot: the centre that covers the least of the spans, and
/// of those the one nearest `near`.
pub(super) fn least_overlap(room: Room, spans: &[(f64, f64)], near: f64) -> f64 {
    let turns = spans.iter().flat_map(|s| [s.0 - room.reach, s.0 + room.reach, s.1 - room.reach, s.1 + room.reach]);
    let candidates = turns.chain([room.lo, room.hi, near]).map(|centre| centre.clamp(room.lo, room.hi));
    let scored: Vec<(f64, f64)> = candidates.map(|centre| (covered(room, spans, centre), centre)).collect();
    let least = scored.iter().map(|score| score.0).fold(f64::INFINITY, f64::min);
    let ties = scored.iter().filter(|score| score.0 <= least + 1e-9);
    ties.min_by(|a, b| (a.1 - near).abs().total_cmp(&(b.1 - near).abs())).map_or(near, |score| score.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room { lo: 0.15, hi: 0.85, reach: 0.16 };

    fn star(x: f32, eta: f32) -> Hazard {
        Hazard { x, width: 0.05, eta: Some(eta), kind: HazardKind::Star }
    }

    fn bar(t: f64, centre: f64) -> BarSpan {
        BarSpan { t, lo: centre - 0.15, hi: centre + 0.15 }
    }

    #[test]
    fn one_span_leaves_a_gap_on_each_side() {
        let free = gaps(ROOM, &[(0.475, 0.525)]);
        assert_eq!(free.len(), 2);
        assert!((free[0].0 - 0.15).abs() < 1e-9 && (free[0].1 - 0.315).abs() < 1e-9);
        assert!((free[1].0 - 0.685).abs() < 1e-9 && (free[1].1 - 0.85).abs() < 1e-9);
        assert_eq!(gaps(ROOM, &[]), vec![(0.15, 0.85)]);
    }

    #[test]
    fn spans_near_an_end_or_each_other_close_the_gap() {
        // Blocks 0.14 to 0.51: nothing is left on the left of it.
        assert_eq!(gaps(ROOM, &[(0.30, 0.35)]), vec![(0.51, 0.85)]);
        // Two stars 0.2 apart: a 0.3 wide bar does not fit between them.
        let free = gaps(ROOM, &[(0.30, 0.35), (0.55, 0.60)]);
        assert_eq!(free.len(), 1);
        assert!((free[0].0 - 0.76).abs() < 1e-9);
        // A narrow bar does fit.
        let narrow = Room { reach: 0.07, ..ROOM };
        let free = gaps(narrow, &[(0.30, 0.35), (0.55, 0.60)]);
        assert_eq!(free.len(), 3);
        assert!((free[1].0 - 0.42).abs() < 1e-9 && (free[1].1 - 0.48).abs() < 1e-9);
    }

    #[test]
    fn a_covered_track_has_no_gap_and_the_least_overlap_is_picked() {
        let spans = [(0.05, 0.10), (0.25, 0.30), (0.45, 0.50), (0.65, 0.70), (0.85, 0.90)];
        assert!(gaps(ROOM, &spans).is_empty());
        let centre = least_overlap(ROOM, &spans, 0.5);
        assert!((ROOM.lo..=ROOM.hi).contains(&centre));
        let cover = covered(ROOM, &spans, centre);
        assert!((cover - 0.05).abs() < 1e-9, "covers {cover}");
        for step in 0..=70 {
            let other = ROOM.lo + f64::from(step) * 0.01;
            assert!(covered(ROOM, &spans, other) >= cover - 1e-9, "{other} covers less");
        }
        // One wide span: lean on the end that is farther out of it.
        let wide = [(0.2, 0.9)];
        assert_eq!(least_overlap(ROOM, &wide, 0.6), ROOM.lo);
    }

    #[test]
    fn a_star_is_a_threat_until_its_impact_and_is_judged_there() {
        let mut tracker = HazardTracker::default();
        let first = tracker.update(bar(0.0, 0.2), &[star(0.5, 0.5)]);
        assert_eq!(first.threats.len(), 1);
        assert!((first.threats[0].impact - 0.5).abs() < 1e-6);
        // The estimate moves with the readings and stays one attack.
        let later = tracker.update(bar(0.3, 0.2), &[star(0.5, 0.22)]);
        assert_eq!(later.threats.len(), 1);
        assert!((later.threats[0].impact - 0.52).abs() < 1e-6);
        // The game stops showing it at the impact; it is settled a little later.
        assert!(tracker.update(bar(0.55, 0.2), &[]).outcomes.is_empty());
        let done = tracker.update(bar(0.61, 0.2), &[]);
        assert!(done.threats.is_empty());
        assert_eq!(done.outcomes.len(), 1);
        assert!(!done.outcomes[0].hit);
        assert!((done.outcomes[0].at - 0.525).abs() < 1e-6);
        assert!(tracker.update(bar(1.0, 0.2), &[]).outcomes.is_empty());
    }

    #[test]
    fn a_bar_on_the_spot_at_the_impact_is_a_hit() {
        let mut tracker = HazardTracker::default();
        tracker.update(bar(0.0, 0.5), &[star(0.5, 0.3)]);
        tracker.update(bar(0.28, 0.5), &[star(0.5, 0.02)]);
        let done = tracker.update(bar(0.5, 0.2), &[]);
        assert_eq!(done.outcomes.len(), 1);
        assert!(done.outcomes[0].hit);
    }

    #[test]
    fn stars_on_one_spot_are_told_apart_by_their_impact() {
        let mut tracker = HazardTracker::default();
        tracker.update(bar(0.0, 0.2), &[star(0.5, 0.2)]);
        let both = tracker.update(bar(0.1, 0.2), &[star(0.5, 0.1), star(0.5, 0.5)]);
        assert_eq!(both.threats.len(), 2);
        // A landed star that still reads "now" is not a new attack.
        let after = tracker.update(bar(0.3, 0.2), &[star(0.5, 0.0), star(0.5, 0.3)]);
        assert_eq!(after.outcomes.len(), 1);
        assert_eq!(after.threats.len(), 1);
        let still = tracker.update(bar(0.5, 0.2), &[star(0.5, 0.0), star(0.5, 0.1)]);
        assert!(still.outcomes.is_empty());
        assert_eq!(still.threats.len(), 1);
    }

    #[test]
    fn garbage_readings_are_dropped_and_an_unknown_time_means_now() {
        let mut tracker = HazardTracker::default();
        let bad = [star(f32::NAN, 0.5), star(0.5, f32::INFINITY), star(0.5, -1.0), star(7.0, 0.5)];
        assert!(tracker.update(bar(0.0, 0.2), &bad).threats.is_empty());
        let untimed = Hazard { x: 0.5, width: 0.1, eta: None, kind: HazardKind::Star };
        let seen = tracker.update(bar(0.1, 0.5), &[untimed]);
        assert_eq!(seen.threats.len(), 1);
        assert_eq!(seen.threats[0].impact, 0.1);
        tracker.update(bar(0.2, 0.2), &[untimed]);
        let gone = tracker.update(bar(0.3, 0.2), &[]);
        assert_eq!(gone.outcomes.len(), 1);
        assert!(!gone.outcomes[0].hit);
    }
}
