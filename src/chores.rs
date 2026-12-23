// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The jobs done between two catches, and whose turn it is. A chore asks for a turn when it is due.
//! One chore runs at a time, and one starts only when the worker says the game is clear: a catch has
//! ended, the mouse is up and no chore window is open. A chore that is due while another runs waits.
//! A chore that runs past its time is reported once, so its owner cancels it with its own clean-up.

use std::time::{Duration, Instant};

/// How long past its expected time a chore may run before it counts as stuck.
pub const GRACE: Duration = Duration::from_secs(15);

/// The chores, first turn first when several are due at once.
// Only the aquarium asks for a turn so far; the other chores are named so that their order is fixed.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Chore {
    RodSwitch,
    Totem,
    Recharge,
    Aquarium,
    Appraise,
    Sovereign,
}

#[derive(Debug, Clone, Copy)]
struct Request {
    chore: Chore,
    expected: Duration,
}

#[derive(Debug, Clone, Copy)]
struct Running {
    chore: Chore,
    deadline: Instant,
    reported: bool,
}

#[derive(Debug, Default)]
pub struct Arbiter {
    due: Vec<Request>,
    running: Option<Running>,
}

impl Arbiter {
    /// `chore` is due and takes about `expected`. Asking again only updates the time.
    pub fn request(&mut self, chore: Chore, expected: Duration) {
        match self.due.iter_mut().find(|request| request.chore == chore) {
            Some(request) => request.expected = expected,
            None => {
                log::debug!("Chore {chore:?}: asked for a turn, expected {} s", expected.as_secs());
                self.due.push(Request { chore, expected });
            }
        }
    }

    /// `chore` is no longer due. A chore that already runs goes on.
    pub fn withdraw(&mut self, chore: Chore) {
        let before = self.due.len();
        self.due.retain(|request| request.chore != chore);
        if self.due.len() != before {
            log::debug!("Chore {chore:?}: no longer due");
        }
    }

    /// Nothing is due any more, as after a stop. A chore that already runs goes on.
    pub fn withdraw_all(&mut self) {
        self.due.clear();
    }

    pub fn running(&self) -> Option<Chore> {
        self.running.map(|running| running.chore)
    }

    #[cfg(test)]
    pub fn is_due(&self, chore: Chore) -> bool {
        self.due.iter().any(|request| request.chore == chore)
    }

    /// Starts `chore` at once, for an owner test with the macro stopped. False when another chore runs.
    pub fn begin_now(&mut self, chore: Chore, now: Instant, expected: Duration) -> bool {
        if self.running.is_some() {
            return false;
        }
        self.due.retain(|request| request.chore != chore);
        self.running = Some(Running { chore, deadline: now + expected + GRACE, reported: false });
        true
    }

    /// The chore whose turn starts now, if one is due. `clear` is the worker's word that a catch has ended,
    /// the mouse is up and the last chore left no window open. The caller starts the chore it is given.
    pub fn begin_next(&mut self, now: Instant, clear: bool) -> Option<Chore> {
        if !clear || self.running.is_some() {
            return None;
        }
        let first = self.due.iter().copied().min_by_key(|request| request.chore)?;
        log::debug!("Chore {:?}: its turn starts, {} due in all", first.chore, self.due.len());
        self.due.retain(|request| request.chore != first.chore);
        self.running = Some(Running { chore: first.chore, deadline: now + first.expected + GRACE, reported: false });
        Some(first.chore)
    }

    /// The running chore, once, when it has run past its time. The caller cancels it with the chore's own
    /// clean-up and calls `finish` when that is done. The turn is not given away before.
    pub fn overdue(&mut self, now: Instant) -> Option<Chore> {
        let running = self.running.as_mut().filter(|running| !running.reported && now >= running.deadline)?;
        running.reported = true;
        log::debug!("Chore {:?}: ran past its time, to be cancelled", running.chore);
        Some(running.chore)
    }

    /// `chore` has ended and cleaned up. The next one may start.
    pub fn finish(&mut self, chore: Chore) {
        if self.running() == Some(chore) {
            log::debug!("Chore {chore:?}: finished, the next turn may start");
            self.running = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_millis(100);

    /// A game with one mouse and one window, and chores that take a set time. Every chore holds the window
    /// open while it runs. A stuck chore never ends by itself; its clean-up closes the window.
    #[derive(Default)]
    struct Yard {
        arbiter: Arbiter,
        reeling: bool,
        window_open: bool,
        mouse_down: bool,
        active: Option<(Chore, Instant)>,
        stuck: Option<Chore>,
        /// What happened, in order.
        log: Vec<String>,
        overlaps: usize,
    }

    impl Yard {
        fn tick(&mut self, now: Instant, work: Duration) {
            if let Some(chore) = self.arbiter.overdue(now) {
                self.log.push(format!("cancel {chore:?}"));
                self.clean_up(chore);
            }
            if let Some((chore, since)) = self.active
                && self.stuck != Some(chore)
                && now.duration_since(since) >= work
            {
                self.log.push(format!("end {chore:?}"));
                self.clean_up(chore);
            }
            let clear = !self.reeling && !self.window_open && !self.mouse_down;
            if let Some(chore) = self.arbiter.begin_next(now, clear) {
                if self.active.is_some() || self.window_open || self.mouse_down || self.reeling {
                    self.overlaps += 1;
                }
                self.log.push(format!("begin {chore:?}"));
                self.active = Some((chore, now));
                self.window_open = true;
                self.mouse_down = true;
            }
        }

        fn clean_up(&mut self, chore: Chore) {
            self.window_open = false;
            self.mouse_down = false;
            self.active = None;
            self.arbiter.finish(chore);
        }

        fn run(&mut self, from: Instant, time: Duration, work: Duration) -> Instant {
            let mut now = from;
            while now.duration_since(from) < time {
                self.tick(now, work);
                now += TICK;
            }
            now
        }
    }

    #[test]
    fn two_due_chores_run_one_after_another_in_priority_order_and_never_overlap() {
        let mut yard = Yard::default();
        let work = Duration::from_secs(2);
        yard.arbiter.request(Chore::Sovereign, work);
        yard.arbiter.request(Chore::Aquarium, work);
        yard.arbiter.request(Chore::RodSwitch, work);
        yard.arbiter.request(Chore::Appraise, work);
        yard.arbiter.request(Chore::Totem, work);
        yard.run(Instant::now(), Duration::from_secs(20), work);
        let order = ["RodSwitch", "Totem", "Aquarium", "Appraise", "Sovereign"];
        let expected: Vec<String> = order.iter().flat_map(|name| [format!("begin {name}"), format!("end {name}")]).collect();
        assert_eq!(yard.log, expected);
        assert_eq!(yard.overlaps, 0);
        assert_eq!(yard.arbiter.running(), None);
    }

    #[test]
    fn a_chore_that_is_due_while_another_runs_waits_its_turn() {
        let mut yard = Yard::default();
        let work = Duration::from_secs(2);
        let t0 = Instant::now();
        yard.arbiter.request(Chore::Aquarium, work);
        let now = yard.run(t0, Duration::from_secs(1), work);
        assert_eq!(yard.arbiter.running(), Some(Chore::Aquarium));
        yard.arbiter.request(Chore::RodSwitch, work);
        yard.tick(now, work);
        assert_eq!(yard.arbiter.running(), Some(Chore::Aquarium), "a higher priority does not cut in");
        assert!(yard.arbiter.is_due(Chore::RodSwitch));
        yard.run(now, Duration::from_secs(10), work);
        assert_eq!(yard.log, ["begin Aquarium", "end Aquarium", "begin RodSwitch", "end RodSwitch"]);
        assert_eq!(yard.overlaps, 0);
    }

    #[test]
    fn a_chore_that_is_due_mid_reel_waits_for_the_catch_to_end() {
        let mut yard = Yard { reeling: true, ..Yard::default() };
        let work = Duration::from_secs(1);
        let t0 = Instant::now();
        yard.arbiter.request(Chore::Aquarium, work);
        let now = yard.run(t0, Duration::from_secs(5), work);
        assert!(yard.log.is_empty(), "nothing starts during the reel");
        assert!(yard.arbiter.is_due(Chore::Aquarium));
        yard.reeling = false;
        yard.run(now, Duration::from_secs(3), work);
        assert_eq!(yard.log, ["begin Aquarium", "end Aquarium"]);
    }

    #[test]
    fn a_stuck_chore_is_cancelled_once_and_cleaned_up_before_the_next_starts() {
        let mut yard = Yard { stuck: Some(Chore::Totem), ..Yard::default() };
        let work = Duration::from_secs(2);
        let t0 = Instant::now();
        yard.arbiter.request(Chore::Totem, work);
        yard.arbiter.request(Chore::Aquarium, work);
        let now = yard.run(t0, work + GRACE - TICK, work);
        assert_eq!(yard.log, ["begin Totem"], "the stuck chore keeps its turn until its time is up");
        assert!(yard.window_open);
        yard.run(now, Duration::from_secs(10), work);
        assert_eq!(yard.log, ["begin Totem", "cancel Totem", "begin Aquarium", "end Aquarium"]);
        assert_eq!(yard.overlaps, 0);
        assert!(!yard.window_open && !yard.mouse_down);
    }

    #[test]
    fn an_overdue_chore_keeps_its_turn_until_its_clean_up_is_done() {
        let mut arbiter = Arbiter::default();
        let t0 = Instant::now();
        arbiter.request(Chore::Aquarium, Duration::from_secs(10));
        arbiter.request(Chore::Appraise, Duration::from_secs(1));
        assert_eq!(arbiter.begin_next(t0, true), Some(Chore::Aquarium));
        let late = t0 + Duration::from_secs(10) + GRACE;
        assert_eq!(arbiter.overdue(late - TICK), None);
        assert_eq!(arbiter.overdue(late), Some(Chore::Aquarium));
        assert_eq!(arbiter.overdue(late + TICK), None, "reported once");
        assert_eq!(arbiter.begin_next(late + TICK, true), None, "the window is still being closed");
        arbiter.finish(Chore::Appraise);
        assert_eq!(arbiter.running(), Some(Chore::Aquarium), "only its own end frees the turn");
        arbiter.finish(Chore::Aquarium);
        assert_eq!(arbiter.begin_next(late + TICK, true), Some(Chore::Appraise));
    }

    #[test]
    fn a_withdrawn_chore_does_not_start_and_asking_twice_is_one_turn() {
        let mut arbiter = Arbiter::default();
        let t0 = Instant::now();
        arbiter.request(Chore::Aquarium, Duration::from_secs(1));
        arbiter.request(Chore::Aquarium, Duration::from_secs(2));
        arbiter.request(Chore::Totem, Duration::from_secs(1));
        arbiter.withdraw(Chore::Totem);
        assert_eq!(arbiter.begin_next(t0, true), Some(Chore::Aquarium));
        arbiter.finish(Chore::Aquarium);
        assert_eq!(arbiter.begin_next(t0, true), None);
        arbiter.request(Chore::Sovereign, Duration::from_secs(1));
        arbiter.withdraw_all();
        assert_eq!(arbiter.begin_next(t0, true), None);
    }
}
