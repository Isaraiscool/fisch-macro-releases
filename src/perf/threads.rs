// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Roblox's threads: how busy each one is (read only), and the "Split Roblox threads" option, which gives the
//! busiest thread (the main/render thread) one physical core of its own and the other threads the rest of the
//! first CCD. If Roblox refuses any thread change, everything already changed is undone and it is not tried
//! again for that Roblox. Nothing is suspended, injected or written.

use super::boost::{ACCESS_DENIED, cpus, error_text};
use std::collections::HashMap;

/// ERROR_INVALID_PARAMETER: the thread ended between the list and the open.
pub const THREAD_GONE: u32 = 87;
/// How many threads the busy list keeps.
pub const TOP: usize = 8;
/// CPU time is counted in 100 ns units.
const UNITS_PER_SECOND: f64 = 10_000_000.0;

/// What may be done to Roblox's threads. Errors are Windows error codes.
pub trait ThreadControl {
    /// The ids of the process's threads.
    fn threads(&mut self, pid: u32) -> Vec<u32>;
    /// Kernel plus user time of a thread, in 100 ns units. Opens the thread for limited query only.
    fn cpu_time(&mut self, tid: u32) -> Option<u64>;
    /// Sets a thread's CPUs and returns the mask it had.
    fn set_affinity(&mut self, tid: u32, mask: u64) -> Result<u64, u32>;
}

/// How busy each thread was between two samples.
#[derive(Default)]
pub struct CpuSampler {
    last: HashMap<u32, u64>,
    at: Option<f64>,
}

/// A thread and its share of one core, in percent.
pub type Busy = (u32, f64);

impl CpuSampler {
    /// Reads every thread's CPU time. From the second call on, returns the threads that used the most CPU since
    /// the call before, busiest first, at most `TOP`.
    pub fn sample(&mut self, sys: &mut dyn ThreadControl, pid: u32, now: f64) -> Option<Vec<Busy>> {
        let times: HashMap<u32, u64> = sys.threads(pid).into_iter().filter_map(|tid| Some((tid, sys.cpu_time(tid)?))).collect();
        let previous = std::mem::replace(&mut self.last, times);
        let since = self.at.replace(now)?;
        let seconds = now - since;
        if seconds <= 0.0 {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let mut busy: Vec<Busy> = self
            .last
            .iter()
            .filter_map(|(&tid, &time)| {
                let used = time.saturating_sub(*previous.get(&tid)?);
                Some((tid, used as f64 / UNITS_PER_SECOND / seconds * 100.0))
            })
            .collect();
        busy.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        busy.truncate(TOP);
        Some(busy)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The busy list as one log line.
pub fn busy_line(busy: &[Busy]) -> String {
    busy.iter().map(|(tid, share)| format!("{tid} {share:.0}%")).collect::<Vec<_>>().join(", ")
}

/// The state of the option for one Roblox.
#[derive(Default)]
pub struct Splitter {
    pid: Option<u32>,
    /// Each changed thread's mask before the first change.
    originals: HashMap<u32, u64>,
    /// The mask each changed thread has now.
    assigned: HashMap<u32, u64>,
    busiest: Option<u32>,
    /// The Roblox that refused, so it is not asked again.
    refused: Option<u32>,
}

impl Splitter {
    /// Gives `busiest` the CPUs `core` and every other thread `rest`. On a refusal, undoes everything and returns
    /// false.
    pub fn apply(&mut self, sys: &mut dyn ThreadControl, pid: u32, busiest: u32, core: u64, rest: u64) -> bool {
        if self.refused == Some(pid) {
            return false;
        }
        if self.pid != Some(pid) {
            // Another Roblox: the old one's threads are gone.
            self.originals.clear();
            self.assigned.clear();
            self.busiest = None;
            self.pid = Some(pid);
        }
        let threads = sys.threads(pid);
        self.originals.retain(|tid, _| threads.contains(tid));
        self.assigned.retain(|tid, _| threads.contains(tid));
        if self.busiest != Some(busiest) {
            log::info!("Split Roblox threads: thread {busiest} gets {}, the rest {}", cpus(core), cpus(rest));
        }
        for &tid in &threads {
            let mask = if tid == busiest { core } else { rest };
            if self.assigned.get(&tid) == Some(&mask) {
                continue;
            }
            match sys.set_affinity(tid, mask) {
                Ok(before) => {
                    self.originals.entry(tid).or_insert(before);
                    self.assigned.insert(tid, mask);
                }
                Err(THREAD_GONE) => {}
                Err(code) => {
                    let why = if code == ACCESS_DENIED { String::new() } else { format!(" ({})", error_text(code)) };
                    log::warn!("Roblox doesn't allow thread changes{why}");
                    self.undo(sys);
                    self.refused = Some(pid);
                    return false;
                }
            }
        }
        self.busiest = Some(busiest);
        true
    }

    /// Puts every changed thread back on the CPUs it had.
    pub fn undo(&mut self, sys: &mut dyn ThreadControl) {
        let had = !self.originals.is_empty();
        for (tid, mask) in self.originals.drain() {
            let _ = sys.set_affinity(tid, mask);
        }
        self.assigned.clear();
        self.busiest = None;
        if had {
            log::info!("Split Roblox threads off: Roblox's threads are back on their own CPUs");
        }
    }

    /// Forgets the refusal, so the next apply tries again (the option was turned off and on).
    pub fn forget_refusal(&mut self) {
        self.refused = None;
    }

    pub fn refused(&self, pid: u32) -> bool {
        self.refused == Some(pid)
    }

    pub fn busiest(&self) -> Option<u32> {
        self.busiest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeThreads {
        /// tid -> (cpu time, affinity)
        threads: HashMap<u32, (u64, u64)>,
        /// Threads whose changes are denied.
        refuse: Vec<u32>,
        changes: u32,
    }

    impl FakeThreads {
        fn with(tids: &[u32]) -> Self {
            Self { threads: tids.iter().map(|&tid| (tid, (0, 0xFFFF))).collect(), ..Self::default() }
        }
        fn mask(&self, tid: u32) -> u64 {
            self.threads[&tid].1
        }
    }

    impl ThreadControl for FakeThreads {
        fn threads(&mut self, _: u32) -> Vec<u32> {
            let mut tids: Vec<u32> = self.threads.keys().copied().collect();
            tids.sort_unstable();
            tids
        }
        fn cpu_time(&mut self, tid: u32) -> Option<u64> {
            self.threads.get(&tid).map(|thread| thread.0)
        }
        fn set_affinity(&mut self, tid: u32, mask: u64) -> Result<u64, u32> {
            if self.refuse.contains(&tid) {
                return Err(ACCESS_DENIED);
            }
            let thread = self.threads.get_mut(&tid).ok_or(THREAD_GONE)?;
            self.changes += 1;
            Ok(std::mem::replace(&mut thread.1, mask))
        }
    }

    #[test]
    fn the_sampler_ranks_threads_by_cpu_share() {
        let mut sys = FakeThreads::with(&[1, 2, 3]);
        let mut sampler = CpuSampler::default();
        assert_eq!(sampler.sample(&mut sys, 9, 0.0), None);
        // Over 2 s: thread 2 used 1.9 s (95 %), thread 1 0.2 s, thread 3 nothing.
        sys.threads.get_mut(&2).expect("thread").0 = 19_000_000;
        sys.threads.get_mut(&1).expect("thread").0 = 2_000_000;
        let busy = sampler.sample(&mut sys, 9, 2.0).expect("a list");
        assert_eq!(busy[0].0, 2);
        assert!((busy[0].1 - 95.0).abs() < 0.01);
        assert_eq!(busy[1].0, 1);
        assert_eq!(busy_line(&busy[..2]), "2 95%, 1 10%");
    }

    #[test]
    fn the_busiest_thread_gets_its_core_and_off_puts_every_thread_back() {
        let mut sys = FakeThreads::with(&[1, 2, 3]);
        let mut splitter = Splitter::default();
        assert!(splitter.apply(&mut sys, 9, 2, 0b11, 0xFFFC));
        assert_eq!((sys.mask(1), sys.mask(2), sys.mask(3)), (0xFFFC, 0b11, 0xFFFC));
        // Applying again changes nothing.
        let changes = sys.changes;
        assert!(splitter.apply(&mut sys, 9, 2, 0b11, 0xFFFC));
        assert_eq!(sys.changes, changes);
        // The busiest thread is now 3; a new thread 4 shows up and thread 1 ends.
        sys.threads.remove(&1);
        sys.threads.insert(4, (0, 0xFFFF));
        assert!(splitter.apply(&mut sys, 9, 3, 0b11, 0xFFFC));
        assert_eq!((sys.mask(2), sys.mask(3), sys.mask(4)), (0xFFFC, 0b11, 0xFFFC));
        assert_eq!(splitter.busiest(), Some(3));
        splitter.undo(&mut sys);
        assert_eq!((sys.mask(2), sys.mask(3), sys.mask(4)), (0xFFFF, 0xFFFF, 0xFFFF), "the first mask each had");
    }

    #[test]
    fn a_refused_thread_undoes_everything_and_that_roblox_is_not_asked_again() {
        let mut sys = FakeThreads::with(&[1, 2, 3]);
        sys.refuse.push(3);
        let mut splitter = Splitter::default();
        assert!(!splitter.apply(&mut sys, 9, 2, 0b11, 0xFFFC));
        assert_eq!((sys.mask(1), sys.mask(2), sys.mask(3)), (0xFFFF, 0xFFFF, 0xFFFF));
        assert!(splitter.refused(9));
        let changes = sys.changes;
        assert!(!splitter.apply(&mut sys, 9, 2, 0b11, 0xFFFC));
        assert_eq!(sys.changes, changes, "no second try");
        // A new Roblox is tried.
        sys.refuse.clear();
        assert!(splitter.apply(&mut sys, 10, 2, 0b11, 0xFFFC));
        assert!(!splitter.refused(10));
    }

    #[test]
    fn a_thread_that_ends_mid_change_is_skipped() {
        struct Vanishing(FakeThreads);
        impl ThreadControl for Vanishing {
            fn threads(&mut self, pid: u32) -> Vec<u32> {
                let mut tids = self.0.threads(pid);
                tids.push(99);
                tids
            }
            fn cpu_time(&mut self, tid: u32) -> Option<u64> {
                self.0.cpu_time(tid)
            }
            fn set_affinity(&mut self, tid: u32, mask: u64) -> Result<u64, u32> {
                self.0.set_affinity(tid, mask)
            }
        }
        let mut sys = Vanishing(FakeThreads::with(&[1, 2]));
        let mut splitter = Splitter::default();
        assert!(splitter.apply(&mut sys, 9, 1, 0b11, 0xFFFC));
        assert_eq!(sys.0.mask(1), 0b11);
    }
}
