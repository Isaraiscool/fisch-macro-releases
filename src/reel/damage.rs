// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! What a hit by each attack really costs. The game takes the progress in one step at the impact, so the drop of
//! the progress bar at a hit is the damage. It depends on the rod, its enchants and the boss, so it is measured and
//! kept from catch to catch. Until an attack has hit, a usual value stands in.

use super::HazardKind;
use std::collections::VecDeque;

/// A drop of at least this much from one reading to the next is a hit, not the fish being out of the bar.
const DROP_LEAST: f64 = 1.0;
/// Readings further apart than this say nothing about a single drop.
const READ_GAP_S: f64 = 0.1;
/// The drop comes this close to the impact.
const AROUND_S: f64 = 0.12;
/// Hits this close together cannot be told apart by their drops.
const TOGETHER_S: f64 = 2.0 * AROUND_S;
/// A hit is worked out this long after its impact, when every hit close to it is known too.
const SETTLE_S: f64 = 0.4;
/// Below this the bar was emptied, and the hit may have been worth more than what was left.
const EMPTY: f64 = 1.0;
/// This many of the last measurements of an attack count.
const KEPT: usize = 5;
/// An attack is never taken to cost less than this share of the usual, nor more than the second value in percent.
const LEAST_SHARE: f64 = 0.25;
const MOST: f64 = 60.0;

/// Progress a hit usually costs, in percent, from the recorded fight. The spear's is a guess above the sword's.
pub(super) fn usual(kind: HazardKind) -> f64 {
    match kind {
        HazardKind::Star => 0.9,
        HazardKind::Arrow => 3.5,
        HazardKind::Sword => 11.0,
        HazardKind::Spear => 15.0,
    }
}

/// An attack that touched the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hit {
    pub kind: HazardKind,
    pub impact: f64,
    /// The bar covered the middle of the attack, so it hit for certain.
    pub square: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Damage {
    seen: [VecDeque<f64>; 4],
    /// The last reading: time and progress.
    last: Option<(f64, f64)>,
    /// Drops of the last moments: time, size, and the progress left.
    drops: VecDeque<(f64, f64, f64)>,
    hits: Vec<Hit>,
}

impl Damage {
    /// Takes the progress in percent as read at `t`, and the hits judged since the last reading. Returns each attack
    /// whose damage was measured now, with that damage.
    pub fn update(&mut self, t: f64, progress: Option<f32>, hits: &[Hit]) -> Vec<(HazardKind, f64)> {
        let now = progress.map(f64::from).filter(|now| now.is_finite());
        if let (Some((since, before)), Some(now)) = (self.last, now)
            && t - since <= READ_GAP_S
            && before - now >= DROP_LEAST
        {
            self.drops.push_back((t, before - now, now));
        }
        if let Some(now) = now {
            self.last = Some((t, now));
        }
        // A star costs less than a drop that can be told from the fish being out.
        self.hits.extend(hits.iter().filter(|hit| hit.kind != HazardKind::Star));
        self.drops.retain(|drop| t - drop.0 <= 2.0 * SETTLE_S);
        let mut found = Vec::new();
        while let Some(first) = self.hits.iter().map(|hit| hit.impact).min_by(f64::total_cmp).filter(|first| t - first >= SETTLE_S) {
            found.extend(self.settle(first));
        }
        found
    }

    /// Works out the hits from the one at `first` to the last that follows on from it.
    fn settle(&mut self, first: f64) -> Option<(HazardKind, f64)> {
        self.hits.sort_by(|a, b| a.impact.total_cmp(&b.impact));
        let mut last = first;
        let count = self.hits.iter().take_while(|hit| {
            let joined = hit.impact - last <= TOGETHER_S;
            last = if joined { hit.impact } else { last };
            joined
        });
        let count = count.count().max(1);
        let group: Vec<Hit> = self.hits.drain(..count).collect();
        let kind = group[0].kind;
        let near = self.drops.iter().filter(|drop| (first - AROUND_S..=last + AROUND_S).contains(&drop.0));
        let (total, left) = near.fold((0.0, f64::INFINITY), |sum, drop| (sum.0 + drop.1, drop.2.min(sum.1)));
        let mixed = group.iter().any(|hit| hit.kind != kind);
        // A touch at the edge that cost nothing was most likely a miss.
        let grazed = total == 0.0 && !group.iter().all(|hit| hit.square);
        let unread = self.last.is_none_or(|(at, _)| at < last);
        if mixed || grazed || unread || left < EMPTY {
            return None;
        }
        let each = total / group.len() as f64;
        let seen = &mut self.seen[kind as usize];
        seen.push_back(each);
        if seen.len() > KEPT {
            seen.pop_front();
        }
        Some((kind, each))
    }

    /// Progress a hit costs, in percent: the middle of what was measured, with the usual value counting as one more.
    pub fn cost(&self, kind: HazardKind) -> f64 {
        let usual = usual(kind);
        let mut all: Vec<f64> = self.seen[kind as usize].iter().copied().chain([usual]).collect();
        all.sort_by(f64::total_cmp);
        let middle = all.len() / 2;
        let cost = if all.len() % 2 == 1 { all[middle] } else { (all[middle - 1] + all[middle]) / 2.0 };
        cost.clamp(LEAST_SHARE * usual, MOST)
    }

    /// Starts a new catch: its clock and its progress start over, what was measured stays.
    pub fn new_catch(self) -> Self {
        Self { seen: self.seen, ..Self::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f64 = 0.01;

    /// Runs a fight that gains 10 % a second, takes `drops` (time, size), and returns what was measured. Each hit is
    /// told 80 ms after its impact, as the tracker does.
    fn fight(damage: &mut Damage, start: f64, drops: &[(f64, f64)], hits: &[Hit]) -> Vec<(HazardKind, f64)> {
        let mut found = Vec::new();
        for i in 0..300 {
            let (t, before) = (f64::from(i) * STEP, f64::from(i - 1) * STEP);
            let lost: f64 = drops.iter().filter(|drop| drop.0 <= t).map(|drop| drop.1).sum();
            let told = |hit: &&Hit| hit.impact + 0.08 <= t && hit.impact + 0.08 > before;
            let told: Vec<Hit> = hits.iter().filter(told).copied().collect();
            found.extend(damage.update(t, Some((start + 10.0 * t - lost).max(0.0) as f32), &told));
        }
        found
    }

    fn hit(kind: HazardKind, impact: f64) -> Hit {
        Hit { kind, impact, square: true }
    }

    #[test]
    fn a_hit_is_measured_and_soon_replaces_the_usual_value() {
        let mut damage = Damage::default();
        assert_eq!(damage.cost(HazardKind::Spear), 15.0);
        let found = fight(&mut damage, 50.0, &[(1.02, 25.0)], &[hit(HazardKind::Spear, 1.0)]);
        assert!(found.len() == 1 && (found[0].1 - 25.0).abs() < 0.3, "{found:?}");
        assert!((damage.cost(HazardKind::Spear) - 20.0).abs() < 0.3);
        damage = damage.new_catch();
        fight(&mut damage, 50.0, &[(1.02, 25.0)], &[hit(HazardKind::Spear, 1.0)]);
        assert!((damage.cost(HazardKind::Spear) - 25.0).abs() < 0.3);
        assert_eq!(damage.cost(HazardKind::Sword), 11.0);
    }

    #[test]
    fn a_burst_shares_its_loss_and_different_attacks_at_once_are_left_out() {
        let mut damage = Damage::default();
        let burst = [hit(HazardKind::Arrow, 1.0), hit(HazardKind::Arrow, 1.2), hit(HazardKind::Arrow, 1.4)];
        let found = fight(&mut damage, 50.0, &[(1.0, 5.0), (1.2, 5.0), (1.4, 5.0)], &burst);
        assert!(!found.is_empty() && found.iter().all(|one| (one.1 - 5.0).abs() < 0.3), "{found:?}");
        let both = [hit(HazardKind::Arrow, 1.0), hit(HazardKind::Sword, 1.05)];
        assert!(fight(&mut Damage::default(), 50.0, &[(1.0, 3.0), (1.05, 11.0)], &both).is_empty());
    }

    #[test]
    fn a_graze_an_emptied_bar_and_a_loss_without_a_hit_teach_nothing() {
        let graze = Hit { square: false, ..hit(HazardKind::Sword, 1.0) };
        assert!(fight(&mut Damage::default(), 50.0, &[], &[graze]).is_empty());
        assert!(fight(&mut Damage::default(), 0.0, &[(1.0, 30.0)], &[hit(HazardKind::Sword, 1.0)]).is_empty());
        assert!(fight(&mut Damage::default(), 50.0, &[(1.0, 8.0)], &[]).is_empty());
        let mut unread = Damage::default();
        unread.update(1.1, None, &[hit(HazardKind::Sword, 1.0)]);
        assert!(unread.update(2.0, None, &[]).is_empty());
    }

    #[test]
    fn a_harmless_attack_still_keeps_some_cost() {
        let mut damage = Damage::default();
        for _ in 0..3 {
            fight(&mut damage, 50.0, &[], &[hit(HazardKind::Sword, 1.0)]);
            damage = damage.new_catch();
        }
        assert_eq!(damage.cost(HazardKind::Sword), LEAST_SHARE * 11.0);
    }
}
