// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Timed route through a boss's attacks. One spot clear of every attack often does not exist when arrows come in
//! bursts or attacks overlap, but a way through them in time does: clear the first, then move for the next. This
//! plans the coming seconds on a grid of bar places and speeds, back from the last impact, and says what each
//! push would cost in progress. When not everything can be avoided the light hit is taken over the heavy one.

use super::damage::Damage;
use super::hazard::Threat;
use super::response::{BarModel, BarState, Limits, Push};
use super::ReelDecision;

/// Time between two choices of the plan.
const STEP_S: f64 = 0.03;
/// Attacks later than this are not planned for yet.
const HORIZON_S: f64 = 1.8;
const PLACES: usize = 72;
const SPEEDS: usize = 21;
/// Fastest bar planned for, until the top speed is known.
const SPEED_CAP: f64 = 1.2;
/// An attack counts as on the bar this long around its impact, plus one game frame.
const IMPACT_S: f64 = 0.03;
/// Progress counted for each second with the fish at the very edge of the bar, where it is easily lost.
const FISH_OFF_CENTRE: f64 = 1.0;
/// Share of the measured cost of losing the fish that counts against a dodge. In the sim a half caught as many of
/// 1000 random fish as the whole (944 and 943) with a fifth fewer hits, and swords and spears seldom hit.
const FISH_SHARE: f64 = 0.5;
/// Share of a hit's cost charged for passing inside the safety gap without a touch.
const NEAR_MISS: f64 = 0.15;
/// Least room kept beside an attack, the room added per second of game frame (a fast bar's speed over two frames),
/// and the most.
const GAP_MIN: f64 = 0.02;
const GAP_PER_FRAME_S: f64 = 1.6;
const GAP_MAX: f64 = 0.08;

/// Room kept between the bar and an attack: wider when the game runs at a low frame rate.
pub(super) fn safety_gap(frame_s: f64) -> f64 {
    (GAP_MIN + GAP_PER_FRAME_S * frame_s.max(0.0)).min(GAP_MAX)
}

/// What the plan is made for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Course<'a> {
    pub model: BarModel,
    pub limits: Limits,
    /// Half the bar width.
    pub half: f64,
    pub threats: &'a [Threat],
    /// Bar-centre range that keeps the fish (or a Noiseform zone) in the bar.
    pub keep: (f64, f64),
    /// How fast that range moves with the fish, and how far it goes before the fish stops.
    pub drift: (f64, f64),
    /// Controller time the bar state is for.
    pub now: f64,
    /// Usual time between two game frames.
    pub frame_s: f64,
    /// Progress lost for each second with the fish out of the bar, in percent, as measured in this fight.
    pub fish_out: f64,
    /// What a hit by each attack costs.
    pub damage: &'a Damage,
}

/// Progress each push costs from here on, in percent, if everything after it is done right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Costs {
    pub left: f64,
    pub right: f64,
}

impl Costs {
    pub fn of(&self, push: Push) -> f64 {
        if push == Push::Left { self.left } else { self.right }
    }

    pub fn best(&self) -> Push {
        if self.left <= self.right { Push::Left } else { Push::Right }
    }
}

/// The grid cells a state lies between, and its share of the way to the next in place and in speed.
#[derive(Debug, Clone, Copy)]
struct Cell {
    at: usize,
    x: f64,
    v: f64,
}

struct Grid {
    limits: Limits,
    top: f64,
}

impl Grid {
    fn state(&self, place: usize, speed: usize) -> BarState {
        let x = self.limits.lo + (self.limits.hi - self.limits.lo) * place as f64 / (PLACES - 1) as f64;
        BarState { x, v: self.top * (2.0 * speed as f64 / (SPEEDS - 1) as f64 - 1.0) }
    }

    fn cell(&self, state: BarState) -> Cell {
        let split = |share: f64, count: usize| {
            let at = share.clamp(0.0, 1.0) * (count - 1) as f64;
            let low = (at as usize).min(count - 2);
            (low, at - low as f64)
        };
        let (place, x) = split((state.x - self.limits.lo) / (self.limits.hi - self.limits.lo).max(1e-6), PLACES);
        let (speed, v) = split((state.v / self.top + 1.0) / 2.0, SPEEDS);
        Cell { at: place * SPEEDS + speed, x, v }
    }
}

fn read(costs: &[f64], cell: Cell) -> f64 {
    let along = |at: usize| costs[at] * (1.0 - cell.v) + costs[at + 1] * cell.v;
    along(cell.at) * (1.0 - cell.x) + along(cell.at + SPEEDS) * cell.x
}

impl Course<'_> {
    /// What standing at `x` costs around the plan's time `t`.
    fn cost(&self, x: f64, t: f64) -> f64 {
        let (speed, far) = self.drift;
        let moved = (speed * t).clamp(far.min(0.0), far.max(0.0));
        let middle = ((self.keep.0 + self.keep.1) / 2.0 + moved).clamp(self.limits.lo, self.limits.hi);
        let reach = ((self.keep.1 - self.keep.0) / 2.0).max(1e-3);
        let off = (x - middle).abs() / reach;
        let fish = if off > 1.0 { FISH_SHARE * self.fish_out } else { FISH_OFF_CENTRE * off };
        let gap = safety_gap(self.frame_s);
        let hits = self.threats.iter().filter(|threat| (threat.impact - self.now - t).abs() <= STEP_S / 2.0 + IMPACT_S + self.frame_s);
        let struck = hits.map(|threat| {
            let room = (x - (threat.lo + threat.hi) / 2.0).abs() - (threat.hi - threat.lo) / 2.0 - self.half;
            // How many steps of the plan this attack counts in, so the whole attack costs one hit.
            let steps = ((STEP_S + 2.0 * (IMPACT_S + self.frame_s)) / STEP_S).max(1.0);
            let share = if room <= 0.0 { 1.0 } else { NEAR_MISS * (1.0 - room / gap).max(0.0) };
            self.damage.cost(threat.kind) * share / steps
        });
        fish * STEP_S + struck.sum::<f64>()
    }

    /// The cost of each push now, or `None` with no attack near enough to plan for.
    pub fn costs(&self, bar: BarState) -> Option<Costs> {
        let left = self.threats.iter().map(|threat| threat.impact - self.now).filter(|left| *left <= HORIZON_S);
        let last = left.fold(f64::NEG_INFINITY, f64::max);
        if last < -(IMPACT_S + self.frame_s) || !last.is_finite() {
            return None;
        }
        let grid = Grid { limits: self.limits, top: self.model.max_speed.unwrap_or(SPEED_CAP).max(0.1) };
        let after = |state: BarState, input: ReelDecision| {
            let mut state = state;
            for _ in 0..3 {
                self.model.step_within(&mut state, input, (STEP_S / 3.0, self.limits));
            }
            state
        };
        let inputs = [self.model.input_for(Push::Left), self.model.input_for(Push::Right)];
        let moves: Vec<[Cell; 2]> = (0..PLACES * SPEEDS)
            .map(|at| inputs.map(|input| grid.cell(after(grid.state(at / SPEEDS, at % SPEEDS), input))))
            .collect();
        let steps = ((last + IMPACT_S + self.frame_s).max(0.0) / STEP_S).ceil() as usize + 1;
        // At the end, being far from the fish costs the way back.
        let back = |x: f64| FISH_SHARE * self.fish_out * ((self.keep.0 + self.drift.1 - x).max(x - self.keep.1 - self.drift.1).max(0.0)) / grid.top;
        let mut costs: Vec<f64> = (0..PLACES * SPEEDS).map(|at| back(grid.state(at / SPEEDS, 0).x)).collect();
        for step in (1..=steps).rev() {
            let here: Vec<f64> = (0..PLACES).map(|place| self.cost(grid.state(place, 0).x, step as f64 * STEP_S)).collect();
            // `costs` holds what comes after the step; standing at the step's end adds `here`.
            costs.iter_mut().enumerate().for_each(|(at, cost)| *cost += here[at / SPEEDS]);
            if step > 1 {
                costs = moves.iter().map(|[left, right]| read(&costs, *left).min(read(&costs, *right))).collect();
            }
        }
        let [left, right] = inputs.map(|input| read(&costs, grid.cell(after(bar, input))));
        Some(Costs { left, right })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reel::HazardKind;

    const HALF: f64 = 0.1;

    fn threat(kind: HazardKind, centre: f64, impact: f64) -> Threat {
        Threat { kind, lo: centre - 0.05, hi: centre + 0.05, impact }
    }

    /// Follows the plan to its end, in a fight where leaving the fish is cheap, and returns which attacks touched the bar.
    fn hits(threats: &[Threat], from: f64) -> Vec<HazardKind> {
        let model = BarModel { hold_accel: 1.5, release_accel: -1.5, max_speed: Some(0.8), restitution: 0.3 };
        let limits = Limits::for_width(2.0 * HALF);
        let damage = Damage::default();
        let (mut bar, mut now, mut struck) = (BarState { x: from, v: 0.0 }, 0.0, Vec::new());
        while now < 2.0 {
            let live: Vec<Threat> = threats.iter().filter(|threat| threat.impact > now).copied().collect();
            let course = Course { model, limits, half: HALF, threats: &live, keep: (0.42, 0.58), drift: (0.0, 0.0), now, frame_s: 0.008, fish_out: 5.0, damage: &damage };
            let push = course.costs(bar).map_or(Push::Left, |costs| costs.best());
            model.step_within(&mut bar, model.input_for(push), (0.01, limits));
            let landed = live.iter().filter(|threat| threat.impact <= now + 0.01);
            struck.extend(landed.filter(|threat| bar.x - HALF < threat.hi && bar.x + HALF > threat.lo).map(|threat| threat.kind));
            now += 0.01;
        }
        struck
    }

    #[test]
    fn attacks_that_cover_the_track_are_cleared_one_after_the_other() {
        // No spot is clear of all three, but there is time to move between them.
        let threats = [threat(HazardKind::Sword, 0.5, 0.9), threat(HazardKind::Arrow, 0.2, 1.5), threat(HazardKind::Spear, 0.8, 1.5)];
        assert_eq!(hits(&threats, 0.5), Vec::new());
    }

    #[test]
    fn the_light_hit_is_taken_when_one_cannot_be_avoided() {
        let wall = [threat(HazardKind::Sword, 0.15, 0.8), threat(HazardKind::Spear, 0.38, 0.8), threat(HazardKind::Arrow, 0.62, 0.8), threat(HazardKind::Sword, 0.85, 0.8)];
        assert_eq!(hits(&wall, 0.4), vec![HazardKind::Arrow]);
    }

    #[test]
    fn the_gap_is_wider_at_a_low_frame_rate() {
        assert!(safety_gap(1.0 / 240.0) < safety_gap(1.0 / 60.0) && safety_gap(1.0 / 60.0) < safety_gap(1.0 / 30.0));
        assert_eq!(safety_gap(1.0), GAP_MAX);
    }

    /// The plan is made at every reading, about 120 times a second, so it has to be quick.
    #[test]
    fn a_plan_is_quick() {
        let threats: Vec<Threat> = (0..5).map(|i| threat(HazardKind::Arrow, 0.2 + 0.15 * f64::from(i), 1.7)).collect();
        let model = BarModel { hold_accel: 1.0, release_accel: -1.0, max_speed: Some(0.8), restitution: 0.5 };
        let damage = Damage::default();
        let course = Course { model, limits: Limits::for_width(0.2), half: HALF, threats: &threats, keep: (0.4, 0.6), drift: (0.0, 0.0), now: 0.0, frame_s: 0.008, fish_out: 28.0, damage: &damage };
        let start = std::time::Instant::now();
        (0..100).for_each(|_| assert!(course.costs(BarState { x: 0.5, v: 0.0 }).is_some()));
        let each = start.elapsed().as_secs_f64() * 10.0;
        println!("one plan takes {each:.2} ms");
        assert!(cfg!(debug_assertions) || each < 4.0, "{each} ms");
    }

    #[test]
    fn with_nothing_near_there_is_no_plan() {
        let model = BarModel { hold_accel: 1.0, release_accel: -1.0, max_speed: None, restitution: 0.5 };
        let damage = Damage::default();
        let course = |threats| Course { model, limits: Limits::for_width(0.2), half: HALF, threats, keep: (0.4, 0.6), drift: (0.0, 0.0), now: 0.0, frame_s: 0.008, fish_out: 28.0, damage: &damage };
        let bar = BarState { x: 0.5, v: 0.0 };
        assert_eq!(course(&[]).costs(bar), None);
        assert_eq!(course(&[threat(HazardKind::Sword, 0.5, 5.0)]).costs(bar), None);
    }
}
