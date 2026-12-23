// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Precise pacing of the worker's fast loop, and a per-minute breakdown of where the tick time goes.
//!
//! A plain `recv_timeout` rounds its wait up to whole milliseconds and wakes on the system timer, so a tick
//! often lands a millisecond or more late, and much later while Windows ignores the timer period of a hidden
//! window. The fast loop instead sleeps on a high-resolution timer until shortly before the deadline and spins
//! the rest of the way, checking for commands all along.

use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use crate::win32::PreciseTimer;

/// The last stretch before a deadline is spun instead of slept: a sleep can wake late, a spin cannot.
pub const SPIN_MARGIN: Duration = Duration::from_micros(500);
/// The longest single sleep, so a command is taken within about this long even in the fast loop.
pub const SLEEP_CHUNK: Duration = Duration::from_millis(2);
/// How often the breakdown is logged.
const REPORT_EVERY: Duration = Duration::from_secs(60);

/// Time for the waiter: the real one, or a fake one in tests.
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, time: Duration);
    /// One short pause while spinning.
    fn pause(&mut self);
}

/// Sleeps on a high-resolution timer, or with `thread::sleep` on a Windows without one.
pub struct PreciseClock {
    timer: Option<PreciseTimer>,
}

impl PreciseClock {
    pub fn new() -> Self {
        Self { timer: PreciseTimer::new() }
    }
}

impl Clock for PreciseClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, time: Duration) {
        if !self.timer.as_ref().is_some_and(|timer| timer.sleep(time)) {
            std::thread::sleep(time);
        }
    }

    fn pause(&mut self) {
        std::thread::yield_now();
    }
}

/// Waits for a command until `deadline`, like `recv_timeout`, but wakes on the deadline to within a few
/// microseconds. A command that comes in while waiting is returned at once.
pub fn wait_until<T>(clock: &mut impl Clock, deadline: Instant, inbox: &Receiver<T>) -> Result<T, RecvTimeoutError> {
    loop {
        match inbox.try_recv() {
            Ok(message) => return Ok(message),
            Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
            Err(TryRecvError::Empty) => {}
        }
        let left = deadline.saturating_duration_since(clock.now());
        if left.is_zero() {
            return Err(RecvTimeoutError::Timeout);
        }
        if left > SPIN_MARGIN {
            clock.sleep((left - SPIN_MARGIN).min(SLEEP_CHUNK));
        } else {
            clock.pause();
        }
    }
}

/// What one fast tick cost.
#[derive(Clone, Copy, Debug, Default)]
pub struct TickSample {
    /// How long after its deadline the tick started.
    pub late: Duration,
    /// The whole step: reads, controller, input and publishing.
    pub work: Duration,
    /// Game memory reads made during the step, and how long they took.
    pub reads: u64,
    pub read_time: Duration,
    /// Whether the step ran past the next deadline, so the next tick started late.
    pub overran: bool,
}

/// Adds the tick samples of one minute up and gives the breakdown once the minute is over.
#[derive(Default)]
pub struct TickProfile {
    started: Option<Instant>,
    ticks: u32,
    late: Duration,
    late_max: Duration,
    work: Duration,
    work_max: Duration,
    reads: u64,
    read_time: Duration,
    overruns: u32,
}

impl TickProfile {
    /// Counts a tick. Once a minute it returns the breakdown of that minute and starts a new one.
    pub fn record(&mut self, now: Instant, sample: TickSample) -> Option<String> {
        let started = *self.started.get_or_insert(now);
        self.ticks += 1;
        self.late += sample.late;
        self.late_max = self.late_max.max(sample.late);
        self.work += sample.work;
        self.work_max = self.work_max.max(sample.work);
        self.reads += sample.reads;
        self.read_time += sample.read_time;
        self.overruns += u32::from(sample.overran);
        if now.saturating_duration_since(started) < REPORT_EVERY {
            return None;
        }
        let line = self.line();
        *self = Self { started: Some(now), ..Self::default() };
        Some(line)
    }

    fn line(&self) -> String {
        let ticks = self.ticks.max(1);
        let micros = |time: Duration| time.as_secs_f64() * 1e6;
        let per_tick = |time: Duration| micros(time) / f64::from(ticks);
        let other = self.work.saturating_sub(self.read_time);
        format!(
            "Tick time over the last minute ({} ticks): step {:.0} us on average (max {:.0} us) = reads {:.0} us ({:.1} reads, {:.2} us each) + controller, input and publishing {:.0} us; wake {:.0} us late on average (max {:.0} us); {} steps ran past the next deadline",
            self.ticks,
            per_tick(self.work),
            micros(self.work_max),
            per_tick(self.read_time),
            self.reads as f64 / f64::from(ticks),
            if self.reads == 0 { 0.0 } else { micros(self.read_time) / self.reads as f64 },
            per_tick(other),
            per_tick(self.late),
            micros(self.late_max),
            self.overruns,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A clock that moves only when slept on or paused. Each sleep overshoots by `overshoot`, as real ones do.
    struct FakeClock {
        now: Instant,
        overshoot: Duration,
        sleeps: Vec<Duration>,
        pauses: u32,
    }

    impl FakeClock {
        fn new(overshoot: Duration) -> Self {
            Self { now: Instant::now(), overshoot, sleeps: Vec::new(), pauses: 0 }
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now
        }

        fn sleep(&mut self, time: Duration) {
            self.sleeps.push(time);
            self.now += time + self.overshoot;
        }

        fn pause(&mut self) {
            self.pauses += 1;
            self.now += Duration::from_micros(10);
        }
    }

    #[test]
    fn the_wait_sleeps_in_chunks_then_spins_and_wakes_on_the_deadline() {
        let (_tx, inbox) = mpsc::channel::<u32>();
        let mut clock = FakeClock::new(Duration::from_micros(100));
        let deadline = clock.now + Duration::from_nanos(8_333_333);
        assert_eq!(wait_until(&mut clock, deadline, &inbox), Err(RecvTimeoutError::Timeout));
        assert!(clock.now >= deadline, "woke before the deadline");
        assert!(clock.now - deadline <= Duration::from_micros(10), "woke {:?} late", clock.now - deadline);
        assert!(clock.sleeps.iter().all(|&sleep| sleep <= SLEEP_CHUNK));
        assert!(clock.sleeps.len() >= 4, "{:?}", clock.sleeps);
        assert!(clock.pauses > 0, "the last stretch is spun");
    }

    #[test]
    fn a_late_sleep_never_carries_the_wait_far_past_the_deadline() {
        let (_tx, inbox) = mpsc::channel::<u32>();
        // A sleep that wakes 400 us late still ends inside the spin margin.
        let mut clock = FakeClock::new(Duration::from_micros(400));
        let deadline = clock.now + Duration::from_millis(5);
        assert_eq!(wait_until(&mut clock, deadline, &inbox), Err(RecvTimeoutError::Timeout));
        assert!(clock.now - deadline <= Duration::from_micros(10), "woke {:?} late", clock.now - deadline);
    }

    #[test]
    fn a_passed_deadline_returns_at_once() {
        let (_tx, inbox) = mpsc::channel::<u32>();
        let mut clock = FakeClock::new(Duration::ZERO);
        let deadline = clock.now;
        clock.now += Duration::from_millis(3);
        assert_eq!(wait_until(&mut clock, deadline, &inbox), Err(RecvTimeoutError::Timeout));
        assert!(clock.sleeps.is_empty() && clock.pauses == 0);
    }

    #[test]
    fn a_waiting_command_is_taken_before_the_deadline() {
        let (tx, inbox) = mpsc::channel();
        tx.send(7).unwrap();
        let mut clock = FakeClock::new(Duration::ZERO);
        let deadline = clock.now + Duration::from_millis(8);
        assert_eq!(wait_until(&mut clock, deadline, &inbox), Ok(7));
        assert!(clock.sleeps.is_empty());
        drop(tx);
        assert_eq!(wait_until(&mut clock, deadline, &inbox), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn the_profile_reports_once_a_minute_with_averages() {
        let mut profile = TickProfile::default();
        let start = Instant::now();
        let sample = TickSample {
            late: Duration::from_micros(20),
            work: Duration::from_micros(400),
            reads: 100,
            read_time: Duration::from_micros(150),
            overran: false,
        };
        assert!(profile.record(start, sample).is_none());
        assert!(profile.record(start + Duration::from_secs(30), TickSample { overran: true, late: Duration::from_micros(60), ..sample }).is_none());
        let line = profile.record(start + Duration::from_secs(60), sample).expect("a report after a minute");
        assert!(line.contains("(3 ticks)"), "{line}");
        assert!(line.contains("step 400 us"), "{line}");
        assert!(line.contains("reads 150 us (100.0 reads, 1.50 us each)"), "{line}");
        assert!(line.contains("publishing 250 us"), "{line}");
        assert!(line.contains("max 60 us"), "{line}");
        assert!(line.contains("1 steps ran past"), "{line}");
        assert!(profile.record(start + Duration::from_secs(61), sample).is_none(), "a new minute starts");
    }
}
