// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! What losing the fish costs in the fight going on now. Rods, enchants and bosses change how fast progress rises
//! with the fish in the bar and falls with it out, so the rates are measured from the progress bar as the fight goes.

use std::collections::VecDeque;

/// Rates of the recorded Legionnaire Lamprey fight, in percent a second, used until this fight's are measured.
const USUAL_GAIN: f64 = 14.0;
const USUAL_LOSS: f64 = 14.0;
/// Progress is compared over this long.
const SPAN_S: f64 = 0.2;
/// This many of the last measurements count. Their median leaves out hits, slashes and other jumps.
const KEPT: usize = 9;
/// The usual rate counts as this many measurements, so one odd one does not decide.
const USUAL_WEIGHT: usize = 2;
/// Close to empty or full the progress cannot move freely and says nothing.
const FREE: (f64, f64) = (2.0, 98.0);
/// The cost of a second without the fish stays in this range.
const COST: (f64, f64) = (1.0, 60.0);

/// The rate of one side: the fish in the bar, or out of it.
#[derive(Debug, Clone, Default)]
struct Rate {
    seen: VecDeque<f64>,
}

impl Rate {
    fn note(&mut self, rate: f64) {
        self.seen.push_back(rate);
        if self.seen.len() > KEPT {
            self.seen.pop_front();
        }
    }

    fn median(&self, usual: f64) -> f64 {
        let mut all: Vec<f64> = self.seen.iter().copied().chain([usual; USUAL_WEIGHT]).collect();
        all.sort_by(f64::total_cmp);
        let middle = all.len() / 2;
        if all.len() % 2 == 1 { all[middle] } else { (all[middle - 1] + all[middle]) / 2.0 }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Stakes {
    gain: Rate,
    loss: Rate,
    /// Where the span under way started: time, progress, fish in the bar.
    from: Option<(f64, f64, bool)>,
}

impl Stakes {
    /// Takes the progress in percent as read at `t`.
    pub fn update(&mut self, t: f64, progress: Option<f32>, inside: bool) {
        let Some(now) = progress.map(f64::from).filter(|now| now.is_finite() && (FREE.0..=FREE.1).contains(now)) else {
            self.from = None;
            return;
        };
        match self.from {
            Some((since, before, was)) if was == inside && t - since < 2.0 * SPAN_S => {
                if t - since >= SPAN_S {
                    let rate = (now - before) / (t - since);
                    if inside { self.gain.note(rate) } else { self.loss.note(-rate) }
                    self.from = Some((t, now, inside));
                }
            }
            _ => self.from = Some((t, now, inside)),
        }
    }

    /// Progress a second with the fish out of the bar costs: what is lost, and what would have been gained.
    pub fn fish_out(&self) -> f64 {
        (self.gain.median(USUAL_GAIN).max(0.0) + self.loss.median(USUAL_LOSS).max(0.0)).clamp(COST.0, COST.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `seconds` of a fight from `progress`, moving by `rate` a second, and returns where it ends.
    fn run(stakes: &mut Stakes, start: (f64, f64), seconds: f64, rate: f64, inside: bool) -> (f64, f64) {
        let steps = (seconds * 100.0) as usize;
        (1..=steps).for_each(|i| {
            let dt = i as f64 / 100.0;
            stakes.update(start.0 + dt, Some((start.1 + rate * dt) as f32), inside);
        });
        (start.0 + seconds, start.1 + rate * seconds)
    }

    #[test]
    fn the_rates_of_this_fight_replace_the_usual_ones() {
        let mut stakes = Stakes::default();
        assert_eq!(stakes.fish_out(), 28.0);
        // A fight that loses progress slowly: leaving the fish is cheap.
        let at = run(&mut stakes, (0.0, 30.0), 2.0, 4.0, true);
        run(&mut stakes, at, 2.0, -1.0, false);
        assert!((stakes.fish_out() - 5.0).abs() < 0.5, "{}", stakes.fish_out());
    }

    #[test]
    fn a_hit_and_an_empty_bar_do_not_change_the_rates() {
        let mut stakes = Stakes::default();
        let at = run(&mut stakes, (0.0, 40.0), 1.6, 15.0, true);
        let before = stakes.fish_out();
        // A sword takes 11 % at once.
        run(&mut stakes, (at.0, at.1 - 11.0), 0.6, 15.0, true);
        assert!((stakes.fish_out() - before).abs() < 1.0);
        run(&mut stakes, (10.0, 0.0), 2.0, 0.0, true);
        stakes.update(13.0, None, true);
        stakes.update(13.1, Some(f32::NAN), true);
        assert!((stakes.fish_out() - before).abs() < 1.0);
    }
}
