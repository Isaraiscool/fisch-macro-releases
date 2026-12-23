// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Fish landing-point estimator. The fish eases toward a target, so its speed
//! is `rate * (target - x)`. The rate is learned live from how the speed falls
//! as the fish advances, and the stop point is `x + v / rate`.

use super::{Line, Sample, Track};

/// Window of fish samples used for the speed fit.
const WINDOW_S: f64 = 0.10;
/// Below this speed (track/s) the fish counts as still.
const SPEED_FLOOR: f64 = 0.004;
/// A sample this far ahead of the expected position means a new target.
const JUMP_FLOOR: f64 = 0.003;
/// Extra jump allowance per unit of speed (seconds of travel).
const JUMP_PER_SPEED_S: f64 = 0.05;
/// A speed fit feeds the rate fit only once its window is this full.
const PURE_SAMPLES: usize = 4;
const PURE_SPAN_S: f64 = 0.05;
/// Rate fit: least points, least travel, least fit quality.
const MIN_POINTS: usize = 5;
const MAX_POINTS: usize = 96;
const MIN_TRAVEL: f64 = 0.008;
const MIN_FIT_QUALITY: f64 = 0.6;
/// The speed must have fallen by this share before its fall is trusted.
const MIN_SPEED_DROP: f64 = 0.15;
/// Accepted easing rates (1/s).
const RATE_MIN: f64 = 0.05;
const RATE_MAX: f64 = 40.0;
/// How fast the kept rate follows the current move's fit.
const RATE_BLEND: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Landing {
    /// Predicted stop point, 0..1.
    pub destination: f64,
    /// Fish speed, track/s.
    pub velocity: f64,
    /// True on the tick a new target was detected.
    pub retargeted: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct LandingEstimator {
    track: Track,
    line: Option<Line>,
    /// Easing rate, kept for the whole catch once known.
    rate: Option<f64>,
    /// (position, speed) pairs of the current move.
    points: Vec<(f64, f64)>,
}

impl LandingEstimator {
    pub fn new() -> Self {
        Self { track: Track::new(WINDOW_S), line: None, rate: None, points: Vec::new() }
    }

    #[cfg(test)]
    pub fn rate(&self) -> Option<f64> {
        self.rate
    }

    /// Feeds one fish sample. `latency` is the lead used before the rate is known.
    pub fn update(&mut self, sample: Sample, latency: f64) -> Landing {
        let retargeted = self.track.is_fresh(sample) && self.jumped(sample);
        if retargeted {
            self.track.keep_last(1);
            self.points.clear();
        }
        if self.track.push(sample) {
            self.line = self.track.line();
            self.learn_rate();
        }
        let velocity = self.line.map_or(0.0, |line| line.v);
        Landing { destination: self.destination(sample.x, latency), velocity, retargeted }
    }

    fn expected(&self, line: Line, t: f64) -> f64 {
        let ahead = t - line.t;
        match self.rate {
            Some(rate) => line.x + line.v / rate * (1.0 - (-rate * ahead).exp()),
            None => line.x + line.v * ahead,
        }
    }

    /// The fish sped up or turned round: it picked a new target.
    fn jumped(&self, sample: Sample) -> bool {
        let (Some(line), Some(last)) = (self.line, self.track.last()) else {
            return false;
        };
        let surprise = sample.x - self.expected(line, sample.t);
        let allowed = JUMP_FLOOR + JUMP_PER_SPEED_S * line.v.abs();
        if line.v.abs() < SPEED_FLOOR {
            return surprise.abs() > allowed;
        }
        let heading = line.v.signum();
        surprise * heading > allowed || (sample.x - last.x) * heading < -JUMP_FLOOR
    }

    fn learn_rate(&mut self) {
        let Some(line) = self.line else { return };
        let pure = self.track.len() >= PURE_SAMPLES && self.track.duration() >= PURE_SPAN_S;
        if !pure || line.v.abs() < SPEED_FLOOR {
            return;
        }
        if self.points.len() >= MAX_POINTS {
            self.points.remove(0);
        }
        self.points.push((line.x, line.v));
        if let Some(fit) = fit_rate(&self.points) {
            self.rate = Some(match self.rate {
                Some(kept) => kept + RATE_BLEND * (fit - kept),
                None => fit,
            });
        }
    }

    fn destination(&self, fish: f64, latency: f64) -> f64 {
        let Some(line) = self.line else { return fish.clamp(0.0, 1.0) };
        if line.v.abs() < SPEED_FLOOR {
            return fish.clamp(0.0, 1.0);
        }
        let stop = match self.rate {
            Some(rate) => line.x + line.v / rate,
            None => fish + line.v * latency,
        };
        stop.clamp(0.0, 1.0)
    }
}

/// Easing rate from speed against position: `v = rate * (target - x)`.
fn fit_rate(points: &[(f64, f64)]) -> Option<f64> {
    if points.len() < MIN_POINTS {
        return None;
    }
    let n = points.len() as f64;
    let x_mean = points.iter().map(|p| p.0).sum::<f64>() / n;
    let v_mean = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - x_mean).powi(2)).sum();
    let svv: f64 = points.iter().map(|p| (p.1 - v_mean).powi(2)).sum();
    let sxv: f64 = points.iter().map(|p| (p.0 - x_mean) * (p.1 - v_mean)).sum();
    let low = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let high = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let fastest = points.iter().map(|p| p.1.abs()).fold(0.0, f64::max);
    let slowest = points.iter().map(|p| p.1.abs()).fold(f64::INFINITY, f64::min);
    let dropped = fastest - slowest >= MIN_SPEED_DROP * fastest;
    if high - low < MIN_TRAVEL || !dropped || sxx <= 0.0 || svv <= 0.0 {
        return None;
    }
    let rate = -sxv / sxx;
    let quality = sxv * sxv / (sxx * svv);
    let usable = quality >= MIN_FIT_QUALITY && (RATE_MIN..=RATE_MAX).contains(&rate);
    usable.then_some(rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK_S: f64 = 1.0 / 120.0;
    const FRAME_S: f64 = 1.0 / 60.0;
    /// Stated tolerance for the landing point, in track fractions.
    const TOLERANCE: f64 = 0.03;

    /// Eases from `from` toward `target`, seen through 60 fps frames.
    fn eased(from: f64, target: f64, rate: f64) -> impl Fn(f64) -> f64 {
        move |t| {
            let frame_t = (t / FRAME_S).floor() * FRAME_S;
            target - (target - from) * (-rate * frame_t).exp()
        }
    }

    fn feed(estimator: &mut LandingEstimator, path: impl Fn(f64) -> f64, span: (f64, f64)) -> Landing {
        let mut t = span.0;
        let mut landing = estimator.update(Sample { t, x: path(t - span.0) }, 0.04);
        while t < span.1 {
            t += TICK_S;
            landing = estimator.update(Sample { t, x: path(t - span.0) }, 0.04);
        }
        landing
    }

    #[test]
    fn landing_point_is_found_after_two_windows() {
        for (rate, target) in [(0.47, 0.7), (1.5, 0.6), (5.0, 0.48)] {
            let mut estimator = LandingEstimator::new();
            let landing = feed(&mut estimator, eased(0.4, target, rate), (0.0, 1.0));
            println!("rate {rate}: learned {:?}, destination {}", estimator.rate(), landing.destination);
            let error = (landing.destination - target).abs();
            assert!(error < TOLERANCE, "rate {rate}: error {error}");
            let learned = estimator.rate().expect("rate");
            assert!((learned / rate - 1.0).abs() < 0.3, "rate {rate}: learned {learned}");
        }
    }

    #[test]
    fn retarget_is_detected_and_the_rate_is_kept() {
        let mut estimator = LandingEstimator::new();
        feed(&mut estimator, eased(0.3, 0.6, 1.5), (0.0, 1.5));
        let rate = estimator.rate().expect("rate");
        let start = eased(0.3, 0.6, 1.5)(1.5);
        let mut seen = false;
        let mut landing = None;
        let path = eased(start, 0.2, 1.5);
        let mut t = 1.5;
        while t < 1.5 + 2.0 * WINDOW_S {
            t += TICK_S;
            let step = estimator.update(Sample { t, x: path(t - 1.5) }, 0.04);
            seen |= step.retargeted;
            landing = Some(step);
        }
        assert!(seen, "retarget not flagged");
        let landing = landing.expect("landing");
        assert!((landing.destination - 0.2).abs() < TOLERANCE, "destination {}", landing.destination);
        assert!((estimator.rate().expect("rate") / rate - 1.0).abs() < 0.3);
    }

    #[test]
    fn still_fish_lands_where_it_is() {
        let mut estimator = LandingEstimator::new();
        let landing = feed(&mut estimator, |_| 0.42, (0.0, 1.0));
        assert_eq!(landing.destination, 0.42);
        assert_eq!(landing.velocity, 0.0);
        assert!(!landing.retargeted);
    }

    #[test]
    fn destination_stays_on_the_track() {
        let mut estimator = LandingEstimator::new();
        let landing = feed(&mut estimator, |t| 0.5 + 3.0 * t, (0.0, 0.15));
        assert!((0.0..=1.0).contains(&landing.destination));
    }
}
