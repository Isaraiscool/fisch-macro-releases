// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! When the next aquarium feeding is due. Food lasts one hour, so a run is due one hour after the last one.
//! A skipped run is tried again after a gap, and after
//! a few skips in a row no run is due until the next start.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Food lasts one hour (docs/AUTO_AQUARIUM.md).
pub const INTERVAL: Duration = Duration::from_secs(60 * 60);
/// How long after a skipped run the next one is tried.
pub const RETRY_GAP: Duration = Duration::from_secs(5 * 60);
/// This many skipped runs in a row end the tries until the next start.
pub const MAX_SKIPS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    interval: Duration,
    /// None: due at once, which is the first run after a start.
    next_due: Option<Instant>,
    /// Skipped runs since the last run that was not skipped.
    skips: u32,
}

impl Schedule {
    pub fn new(interval: Duration) -> Self {
        Self { interval, next_due: None, skips: 0 }
    }

    pub fn is_due(&self, now: Instant) -> bool {
        !self.gave_up() && self.next_due.is_none_or(|due| now >= due)
    }

    pub fn mark_ran(&mut self, now: Instant) {
        self.skips = 0;
        self.next_due = Some(now + self.interval);
    }

    /// A run was skipped: the next one waits `RETRY_GAP`. Returns true when this skip ends the tries.
    pub fn mark_skipped(&mut self, now: Instant) -> bool {
        self.skips += 1;
        self.next_due = Some(now + RETRY_GAP);
        self.gave_up()
    }

    /// True after `MAX_SKIPS` skipped runs in a row. Nothing is due until `reset`.
    pub fn gave_up(&self) -> bool {
        self.skips >= MAX_SKIPS
    }

    /// Due again at once and with no skips counted.
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.next_due = None;
        self.skips = 0;
    }

    /// The last feed finished at `fed` (wall clock): the next one is due an interval after it, not at once.
    /// A feed older than the interval, or one dated in the future (a changed clock), changes nothing.
    pub fn resume(&mut self, now: Instant, fed: SystemTime, wall_now: SystemTime) {
        if let Ok(ago) = wall_now.duration_since(fed)
            && ago < self.interval
        {
            self.next_due = Some(now + (self.interval - ago));
        }
    }

    /// After a stop: the skips are forgotten, so a new Start tries again, but a feed that was done keeps its hour.
    /// Without a feed done yet, the first run after the start is due at once.
    pub fn forget_skips(&mut self) {
        if self.gave_up() {
            self.next_due = None;
        }
        self.skips = 0;
    }
}

/// The file in the app folder that remembers when the last feed finished, so closing the app keeps the hour.
pub const LAST_FED_FILE: &str = "aquarium-last-fed.txt";

/// Writes the time of the last feed (seconds since 1970) to `dir`.
pub fn save_last_fed(dir: &Path, at: SystemTime) -> std::io::Result<()> {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    std::fs::write(dir.join(LAST_FED_FILE), secs.to_string())
}

/// The time of the last feed saved in `dir`, if there is a readable one.
pub fn load_last_fed(dir: &Path) -> Option<SystemTime> {
    let text = std::fs::read_to_string(dir.join(LAST_FED_FILE)).ok()?;
    let secs: u64 = text.trim().parse().ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_feed_keeps_its_hour_after_the_app_reopens() {
        let dir = std::env::temp_dir().join(format!("lurebound-fed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        save_last_fed(&dir, wall).unwrap();
        let fed = load_last_fed(&dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let now = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        schedule.resume(now, fed, wall + Duration::from_secs(20 * 60));
        assert!(!schedule.is_due(now + Duration::from_secs(39 * 60)), "fed 20 min ago: not due for 40 more minutes");
        assert!(schedule.is_due(now + Duration::from_secs(40 * 60)));
        let mut old = Schedule::new(INTERVAL);
        old.resume(now, fed, wall + Duration::from_secs(2 * 3600));
        assert!(old.is_due(now), "a feed over an hour ago changes nothing");
        let mut future = Schedule::new(INTERVAL);
        future.resume(now, wall + Duration::from_secs(600), wall);
        assert!(future.is_due(now), "a feed dated in the future is ignored");
    }

    #[test]
    fn a_stop_keeps_the_hour_of_a_done_feed_but_forgets_the_skips() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        schedule.mark_ran(t0);
        schedule.forget_skips();
        assert!(!schedule.is_due(t0 + Duration::from_secs(10)), "a restart right after a feed does not feed again");
        assert!(schedule.is_due(t0 + INTERVAL));
        let mut stuck = Schedule::new(INTERVAL);
        (0..MAX_SKIPS).for_each(|_| { stuck.mark_skipped(t0); });
        stuck.forget_skips();
        assert!(stuck.is_due(t0), "after giving up, a new Start tries at once");
    }

    #[test]
    fn the_first_run_is_due_at_once() {
        let schedule = Schedule::new(INTERVAL);
        assert!(schedule.is_due(Instant::now()));
    }

    #[test]
    fn a_run_is_due_again_one_interval_later() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        schedule.mark_ran(t0);
        assert!(!schedule.is_due(t0));
        assert!(!schedule.is_due(t0 + INTERVAL - Duration::from_millis(1)));
        assert!(schedule.is_due(t0 + INTERVAL));
    }

    #[test]
    fn reset_makes_the_next_run_due_at_once() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        schedule.mark_ran(t0);
        schedule.reset();
        assert!(schedule.is_due(t0));
    }

    #[test]
    fn a_skipped_run_is_tried_again_after_the_retry_gap() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        assert!(!schedule.mark_skipped(t0));
        assert!(!schedule.is_due(t0 + RETRY_GAP - Duration::from_millis(1)));
        assert!(schedule.is_due(t0 + RETRY_GAP));
    }

    #[test]
    fn three_skips_in_a_row_end_the_tries_until_a_reset() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        assert!(!schedule.mark_skipped(t0));
        assert!(!schedule.mark_skipped(t0));
        assert!(schedule.mark_skipped(t0));
        assert!(schedule.gave_up());
        assert!(!schedule.is_due(t0 + INTERVAL * 10));
        schedule.reset();
        assert!(!schedule.gave_up());
        assert!(schedule.is_due(t0));
    }

    #[test]
    fn a_run_that_was_not_skipped_starts_the_skip_count_again() {
        let t0 = Instant::now();
        let mut schedule = Schedule::new(INTERVAL);
        schedule.mark_skipped(t0);
        schedule.mark_skipped(t0);
        schedule.mark_ran(t0);
        assert!(!schedule.mark_skipped(t0));
        schedule.mark_skipped(t0);
        schedule.mark_ran(t0);
        assert!(!schedule.mark_skipped(t0));
    }
}
