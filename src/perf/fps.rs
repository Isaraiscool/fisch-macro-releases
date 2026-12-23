// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Roblox's frame rate, worked out from two values in its VisualEngine: a frame counter that goes up by one
//! for every rendered frame and the render clock in seconds. Both sit at raw offsets no offsets feed lists, so
//! every reading is checked: the counter must move at 5 to 1000 frames a second and the clock must keep pace
//! with the wall clock. Anything else reads as "FPS unknown".

use std::collections::VecDeque;

/// Where the frame counter (u32) sits in the VisualEngine. Found with `fisch-macro fpsprobe`: it went up by one
/// per frame, at the same rate as the render clock's changes.
pub const FRAME_COUNTER: usize = 0x10;
/// Where the render clock (f64 seconds) sits in the VisualEngine.
pub const RENDER_CLOCK: usize = 0x28;

/// The lowest and highest frame rate believed. Outside it the offsets are taken to be wrong.
pub const MIN_FPS: f64 = 5.0;
pub const MAX_FPS: f64 = 1000.0;
/// How far the render clock may drift from the wall clock between two samples, as a share of the time between.
const CLOCK_SLACK: f64 = 0.25;
/// Plus this much in seconds, for a sample taken just before or after a frame.
const CLOCK_SLACK_S: f64 = 0.05;
/// The average is taken over this much time.
const AVERAGE_S: f64 = 1.0;
/// It needs at least this much time to be shown.
const AVERAGE_MIN_S: f64 = 0.5;
/// The low is the slowest step of this much recent time.
const LOW_S: f64 = 10.0;
/// Steps needed before a low is shown.
const LOW_MIN_STEPS: usize = 4;
/// Bad samples in a row after which the source is taken to be lost and is looked up again.
const LOST_AFTER: u32 = 8;

/// One read of the two values, `at` seconds from any fixed start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub at: f64,
    pub frames: u32,
    pub clock: f64,
}

/// What the estimator makes of the samples so far.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    /// Frames a second over the last second, and the slowest sample step of the last 10 s when there are enough.
    Fps { average: f64, low: Option<f64> },
    Unknown,
}

#[derive(Default)]
pub struct FpsEstimator {
    samples: VecDeque<Sample>,
    bad_streak: u32,
    /// Frames and seconds counted since the last minute report.
    minute_frames: u64,
    minute_seconds: f64,
}

impl FpsEstimator {
    /// Takes a sample (None when it could not be read) and returns the reading it gives.
    pub fn push(&mut self, sample: Option<Sample>) -> Reading {
        let Some(sample) = sample else {
            return self.bad();
        };
        if !sample.at.is_finite() || !sample.clock.is_finite() {
            return self.bad();
        }
        if let Some(last) = self.samples.back().copied() {
            let dt = sample.at - last.at;
            if dt <= 0.0 {
                return self.reading(sample.at);
            }
            // Wrapping: a counter that went back shows as a huge step and is refused below.
            let frames = f64::from(sample.frames.wrapping_sub(last.frames));
            let ticked = sample.clock - last.clock;
            let rate = frames / dt;
            let clock_ok = (ticked - dt).abs() <= dt * CLOCK_SLACK + CLOCK_SLACK_S;
            if !clock_ok || rate > MAX_FPS * 1.5 + 2.0 / dt {
                self.samples.clear();
                self.samples.push_back(sample);
                return self.bad();
            }
            self.minute_frames += u64::from(sample.frames.wrapping_sub(last.frames));
            self.minute_seconds += dt;
        }
        self.samples.push_back(sample);
        while self.samples.front().is_some_and(|old| sample.at - old.at > LOW_S + 0.5) {
            self.samples.pop_front();
        }
        let reading = self.reading(sample.at);
        if reading == Reading::Unknown && self.samples.len() > 1 {
            // Enough time has passed but the rate is not believable.
            let span = sample.at - self.samples.front().map_or(sample.at, |first| first.at);
            if span >= AVERAGE_MIN_S {
                return self.bad();
            }
        } else {
            self.bad_streak = 0;
        }
        reading
    }

    fn bad(&mut self) -> Reading {
        self.bad_streak = self.bad_streak.saturating_add(1);
        Reading::Unknown
    }

    /// The reading from the samples kept, at time `now`.
    fn reading(&self, now: f64) -> Reading {
        let Some(last) = self.samples.back() else { return Reading::Unknown };
        // The oldest sample within the last second, or failing that the newest one before it.
        let Some(first) = self.samples.iter().find(|old| now - old.at <= AVERAGE_S + 0.05) else {
            return Reading::Unknown;
        };
        let span = last.at - first.at;
        if span < AVERAGE_MIN_S {
            return Reading::Unknown;
        }
        let average = f64::from(last.frames.wrapping_sub(first.frames)) / span;
        if !(MIN_FPS..=MAX_FPS).contains(&average) {
            return Reading::Unknown;
        }
        let steps: Vec<f64> = self
            .samples
            .iter()
            .zip(self.samples.iter().skip(1))
            .filter(|(_, b)| now - b.at <= LOW_S)
            .map(|(a, b)| f64::from(b.frames.wrapping_sub(a.frames)) / (b.at - a.at))
            .collect();
        let low = (steps.len() >= LOW_MIN_STEPS).then(|| steps.iter().copied().fold(f64::INFINITY, f64::min));
        Reading::Fps { average, low }
    }

    /// True after enough bad samples in a row that the source should be looked up again.
    pub fn lost(&self) -> bool {
        self.bad_streak >= LOST_AFTER
    }

    /// Forgets everything, for a new Roblox or a new source.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The average frame rate since the last call, when it is believable; starts a new count.
    pub fn take_minute(&mut self) -> Option<f64> {
        let (frames, seconds) = (self.minute_frames, self.minute_seconds);
        self.minute_frames = 0;
        self.minute_seconds = 0.0;
        #[allow(clippy::cast_precision_loss)]
        let rate = frames as f64 / seconds;
        (seconds > 1.0 && (MIN_FPS..=MAX_FPS).contains(&rate)).then_some(rate)
    }
}

/// The two values from 0x20 bytes read at `VisualEngine + FRAME_COUNTER`.
pub fn decode(bytes: &[u8; 0x20], at: f64) -> Sample {
    let frames = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let clock_at = RENDER_CLOCK - FRAME_COUNTER;
    let mut clock = [0u8; 8];
    clock.copy_from_slice(&bytes[clock_at..clock_at + 8]);
    Sample { at, frames, clock: f64::from_le_bytes(clock) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f64 = 0.25;

    /// Pushes samples of a steady `fps`, `count` of them from time `start`, and returns the last reading.
    fn feed(estimator: &mut FpsEstimator, fps: f64, start: f64, count: usize) -> Reading {
        let mut reading = Reading::Unknown;
        for i in 0..count {
            #[allow(clippy::cast_precision_loss)]
            let at = start + i as f64 * STEP;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let frames = (1_000_000.0 + at * fps) as u32;
            reading = estimator.push(Some(Sample { at, frames, clock: 5000.0 + at }));
        }
        reading
    }

    fn average(reading: Reading) -> f64 {
        match reading {
            Reading::Fps { average, .. } => average,
            Reading::Unknown => panic!("expected a frame rate"),
        }
    }

    #[test]
    fn a_steady_240_reads_240_with_a_low_close_to_it() {
        let mut estimator = FpsEstimator::default();
        let reading = feed(&mut estimator, 240.0, 0.0, 20);
        assert!((average(reading) - 240.0).abs() < 1.5, "{reading:?}");
        let Reading::Fps { low: Some(low), .. } = reading else { panic!("no low: {reading:?}") };
        assert!(low > 230.0, "{low}");
        assert!(!estimator.lost());
        let minute = estimator.take_minute().expect("a minute rate");
        assert!((minute - 240.0).abs() < 1.5);
    }

    #[test]
    fn the_first_half_second_is_unknown() {
        let mut estimator = FpsEstimator::default();
        assert_eq!(feed(&mut estimator, 240.0, 0.0, 2), Reading::Unknown);
        assert!(!estimator.lost(), "too few samples is not a lost source");
    }

    #[test]
    fn jitter_in_sample_times_keeps_the_average_and_a_stutter_shows_in_the_low() {
        let mut estimator = FpsEstimator::default();
        let mut frames = 0u32;
        let mut at = 0.0;
        let mut reading = Reading::Unknown;
        for i in 0..40 {
            // Samples come 200 to 300 ms apart; one step renders at 60 fps.
            let dt = if i % 2 == 0 { 0.2 } else { 0.3 };
            let fps = if i == 30 { 60.0 } else { 200.0 };
            at += dt;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                frames += (fps * dt) as u32;
            }
            reading = estimator.push(Some(Sample { at, frames, clock: at + 0.004 * f64::from(i % 3) }));
        }
        let Reading::Fps { average, low: Some(low) } = reading else { panic!("{reading:?}") };
        assert!((average - 200.0).abs() < 10.0, "{average}");
        assert!((low - 60.0).abs() < 1.0, "{low}");
    }

    #[test]
    fn a_frozen_roblox_reads_unknown_and_the_source_is_kept_until_it_stays_bad() {
        let mut estimator = FpsEstimator::default();
        feed(&mut estimator, 240.0, 0.0, 10);
        // Counter and clock both stop.
        let mut reading = Reading::Fps { average: 0.0, low: None };
        for i in 0..4 {
            reading = estimator.push(Some(Sample { at: 2.5 + f64::from(i) * STEP, frames: 1_000_600, clock: 5002.5 }));
        }
        assert_eq!(reading, Reading::Unknown);
        assert!(!estimator.lost());
        for i in 4..12 {
            estimator.push(Some(Sample { at: 2.5 + f64::from(i) * STEP, frames: 1_000_600, clock: 5002.5 }));
        }
        assert!(estimator.lost());
        // It comes back.
        estimator.reset();
        assert!((average(feed(&mut estimator, 144.0, 10.0, 8)) - 144.0).abs() < 1.5);
    }

    #[test]
    fn garbage_values_never_give_a_frame_rate() {
        let mut estimator = FpsEstimator::default();
        let mut seed = 0x1234_5678u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for i in 0..200 {
            let raw = next();
            #[allow(clippy::cast_possible_truncation)]
            let sample = Sample { at: f64::from(i) * STEP, frames: raw as u32, clock: f64::from_bits(next()) };
            assert_eq!(estimator.push(Some(sample)), Reading::Unknown, "sample {i}: {sample:?}");
        }
        assert!(estimator.lost());
        assert_eq!(estimator.take_minute(), None);
    }

    #[test]
    fn a_counter_that_moves_without_the_clock_or_too_fast_is_refused() {
        let mut estimator = FpsEstimator::default();
        for i in 0..12 {
            let at = f64::from(i) * STEP;
            // A pointer-sized value that grows by 2000 a step: 8000 fps.
            estimator.push(Some(Sample { at, frames: 2000 * i as u32, clock: 7.0 + at }));
        }
        assert!(estimator.lost());
        let mut estimator = FpsEstimator::default();
        for i in 0..12 {
            let at = f64::from(i) * STEP;
            estimator.push(Some(Sample { at, frames: 60 * i as u32, clock: 7.0 }));
        }
        assert!(estimator.lost(), "a clock that stands still while frames count is not the render clock");
    }

    #[test]
    fn unreadable_samples_count_as_bad() {
        let mut estimator = FpsEstimator::default();
        for _ in 0..8 {
            assert_eq!(estimator.push(None), Reading::Unknown);
        }
        assert!(estimator.lost());
    }

    #[test]
    fn decode_reads_the_counter_and_the_clock() {
        let mut bytes = [0u8; 0x20];
        bytes[..4].copy_from_slice(&1_455_655u32.to_le_bytes());
        bytes[0x18..].copy_from_slice(&14_545.756f64.to_le_bytes());
        let sample = decode(&bytes, 3.0);
        assert_eq!(sample, Sample { at: 3.0, frames: 1_455_655, clock: 14_545.756 });
    }
}
