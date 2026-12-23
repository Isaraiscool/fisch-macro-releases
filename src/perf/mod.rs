// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The performance helper, run on its own thread:
//! - Roblox's frame rate, read from its memory (read only), for the Main tab and once a minute in the log;
//! - "Performance boost": Roblox at high priority on the first CCD, Lurebound on the last CCD;
//! - "Split Roblox threads": the busiest Roblox thread gets a core of its own;
//! - in debug logs, Roblox's busiest threads every few minutes (read only).
//!
//! Everything it changed is put back when an option is turned off and when Lurebound closes.

pub mod boost;
pub mod fps;
pub(crate) mod sys;
pub mod threads;

use crate::process::{self, Process};
use boost::{Booster, Layout, cpus};
use fps::{FpsEstimator, Reading};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use threads::{CpuSampler, Splitter, busy_line};

/// The frame rate aimed for.
pub const TARGET_FPS: u32 = 240;
/// How often the helper wakes.
const TICK: Duration = Duration::from_millis(250);
/// How often Roblox is looked for.
const FIND_EVERY_S: f64 = 2.0;
/// How often a lost frame source is looked up again, at most.
const RESOLVE_EVERY_S: f64 = 5.0;
/// How often the frame rate is logged.
const LOG_EVERY_S: f64 = 60.0;
/// Time between two thread CPU samples.
const CPU_SAMPLE_S: f64 = 2.0;
/// How often the busiest threads go to the debug log.
const BUSY_LOG_EVERY_S: f64 = 300.0;
/// How often the busiest thread is looked for again while threads are split.
const SPLIT_EVERY_S: f64 = 30.0;

static WANT_BOOST: AtomicBool = AtomicBool::new(false);
static WANT_SPLIT: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static RUNNER: Mutex<Option<(Sender<()>, JoinHandle<()>)>> = Mutex::new(None);

/// What the helper last saw, for the window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Roblox is running.
    pub roblox: bool,
    /// Frames a second over the last second and the low, when known.
    pub fps: Option<(f64, Option<f64>)>,
    /// What the boost is doing, while it is on.
    pub boost: Option<String>,
    /// What the thread split is doing, while it is on.
    pub split: Option<String>,
}

/// Starts the helper. A second call does nothing.
pub fn start() {
    let Ok(mut runner) = RUNNER.lock() else { return };
    if runner.is_some() {
        return;
    }
    let (stop, inbox) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("perf".into()).spawn(move || {
        let mut runtime = Runtime::new();
        let started = Instant::now();
        loop {
            runtime.step(started.elapsed().as_secs_f64());
            match inbox.recv_timeout(TICK) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        runtime.shut_down();
    });
    match spawned {
        Ok(handle) => *runner = Some((stop, handle)),
        Err(error) => log::warn!("Performance helper did not start: {error}"),
    }
}

/// Stops the helper and puts back everything it changed. Waits for it.
pub fn stop() {
    let taken = RUNNER.lock().ok().and_then(|mut runner| runner.take());
    if let Some((stop, handle)) = taken {
        let _ = stop.send(());
        let _ = handle.join();
    }
}

/// The options as set in the window. Cheap; called every frame.
pub fn set_wanted(boost: bool, split: bool) {
    WANT_BOOST.store(boost, Ordering::Relaxed);
    WANT_SPLIT.store(split, Ordering::Relaxed);
}

/// What the helper last saw. Default when it is not running.
pub fn status() -> Status {
    STATUS.lock().ok().and_then(|status| status.clone()).unwrap_or_default()
}

/// The Roblox being watched, opened for reading.
struct Watched {
    pid: u32,
    process: Option<Process>,
    /// The VisualEngine, when found.
    visual_engine: Option<usize>,
}

struct Runtime {
    sys: sys::Windows,
    layout: Option<Layout>,
    booster: Booster,
    splitter: Splitter,
    sampler: CpuSampler,
    estimator: FpsEstimator,
    reading: Reading,
    roblox: Option<Watched>,
    busy: Option<Vec<threads::Busy>>,
    split_wanted: bool,
    next_find: f64,
    next_resolve: f64,
    next_log: f64,
    next_cpu_sample: f64,
    next_busy_log: f64,
    next_split: f64,
}

impl Runtime {
    fn new() -> Self {
        let layout = sys::cpu_layout();
        match layout {
            Some(layout) => log::info!(
                "Performance helper: Roblox's CCD is {}, Lurebound's {}, main core {}",
                cpus(layout.roblox),
                layout.own.map_or("the same".to_string(), cpus),
                cpus(layout.main_core)
            ),
            None => log::warn!("Performance helper: can't read the CPU layout"),
        }
        Self {
            sys: sys::Windows,
            layout,
            booster: Booster::default(),
            splitter: Splitter::default(),
            sampler: CpuSampler::default(),
            estimator: FpsEstimator::default(),
            reading: Reading::Unknown,
            roblox: None,
            busy: None,
            split_wanted: false,
            next_find: 0.0,
            next_resolve: 0.0,
            next_log: LOG_EVERY_S,
            next_cpu_sample: 0.0,
            next_busy_log: 10.0,
            next_split: 0.0,
        }
    }

    fn step(&mut self, now: f64) {
        if now >= self.next_find {
            self.next_find = now + FIND_EVERY_S;
            self.find_roblox();
        }
        self.read_fps(now);
        let pid = self.roblox.as_ref().map(|watched| watched.pid);
        let want_boost = WANT_BOOST.load(Ordering::Relaxed);
        // Threads first: their masks go back while Roblox still has the boost's CPUs, then the boost puts the
        // process mask back, which resets every thread.
        let split_status = self.split(now, want_boost, pid);
        self.booster.update(&mut self.sys, want_boost, pid, self.layout);
        self.sample_threads(now, pid);
        if now >= self.next_log {
            self.next_log = now + LOG_EVERY_S;
            match self.estimator.take_minute() {
                Some(rate) => log::info!("Roblox FPS: {rate:.0} on average over the last minute (target {TARGET_FPS})"),
                None if pid.is_some() => log::info!("Roblox FPS: unknown over the last minute"),
                None => {}
            }
        }
        let status = Status {
            roblox: pid.is_some(),
            fps: match self.reading {
                Reading::Fps { average, low } => Some((average, low)),
                Reading::Unknown => None,
            },
            boost: if want_boost { self.booster.status().map(str::to_string) } else { None },
            split: split_status,
        };
        if let Ok(mut shared) = STATUS.lock() {
            *shared = Some(status);
        }
    }

    fn find_roblox(&mut self) {
        let pid = process::find_roblox().map(|(pid, _)| pid);
        if self.roblox.as_ref().map(|watched| watched.pid) == pid {
            return;
        }
        self.estimator.reset();
        self.reading = Reading::Unknown;
        self.sampler.reset();
        self.busy = None;
        self.next_split = 0.0;
        self.roblox = pid.map(|pid| {
            let process = Process::attach(pid).map_err(|error| log::debug!("Performance helper: {error}")).ok();
            Watched { pid, process, visual_engine: None }
        });
        self.next_resolve = 0.0;
    }

    /// Reads the frame counter once and updates the reading. Looks the VisualEngine up when it is not known or
    /// the readings went bad.
    fn read_fps(&mut self, now: f64) {
        let Some(watched) = self.roblox.as_mut() else {
            self.reading = Reading::Unknown;
            return;
        };
        let Some(process) = watched.process.as_ref() else { return };
        if (watched.visual_engine.is_none() || self.estimator.lost()) && now >= self.next_resolve {
            self.next_resolve = now + RESOLVE_EVERY_S;
            watched.visual_engine = visual_engine(process);
            self.estimator.reset();
        }
        let sample = watched.visual_engine.and_then(|engine| {
            let mut bytes = [0u8; 0x20];
            process.read_bytes(engine + fps::FRAME_COUNTER, &mut bytes).then(|| fps::decode(&bytes, now))
        });
        self.reading = self.estimator.push(sample);
    }

    /// Splits Roblox's threads while the option and the boost are on; undoes it when either goes off.
    fn split(&mut self, now: f64, want_boost: bool, pid: Option<u32>) -> Option<String> {
        let wanted = WANT_SPLIT.load(Ordering::Relaxed);
        if !wanted && self.split_wanted {
            self.splitter.forget_refusal();
        }
        self.split_wanted = wanted;
        let active = wanted && want_boost && pid.is_some() && self.booster.boosted() == pid;
        if !active {
            self.splitter.undo(&mut self.sys);
            return wanted.then(|| if want_boost { "Waiting for the boost".into() } else { "Needs Performance boost on".into() });
        }
        let (pid, layout) = (pid?, self.layout?);
        if self.splitter.refused(pid) {
            return Some("Roblox doesn't allow thread changes".into());
        }
        let rest = layout.roblox & !layout.main_core;
        if now >= self.next_split
            && let Some(&(busiest, _)) = self.busy.as_ref().and_then(|busy| busy.first())
        {
            self.next_split = now + SPLIT_EVERY_S;
            if !self.splitter.apply(&mut self.sys, pid, busiest, layout.main_core, rest) {
                return Some("Roblox doesn't allow thread changes".into());
            }
        }
        Some(match self.splitter.busiest() {
            Some(tid) => format!("Thread {tid} on {}, the rest on {}", cpus(layout.main_core), cpus(rest)),
            None => "Finding the busiest thread".into(),
        })
    }

    /// Samples the threads' CPU time while the split needs it or the debug list is due.
    fn sample_threads(&mut self, now: f64, pid: Option<u32>) {
        let Some(pid) = pid else { return };
        let needed = self.split_wanted || now + CPU_SAMPLE_S * 1.5 >= self.next_busy_log;
        if !needed {
            self.sampler.reset();
            self.busy = None;
            return;
        }
        if now < self.next_cpu_sample {
            return;
        }
        self.next_cpu_sample = now + CPU_SAMPLE_S;
        let Some(busy) = self.sampler.sample(&mut self.sys, pid, now) else { return };
        if now >= self.next_busy_log {
            self.next_busy_log = now + BUSY_LOG_EVERY_S;
            if busy.is_empty() {
                log::debug!("Roblox threads: none could be read");
            } else {
                log::debug!("Roblox's busiest threads (thread id, share of one core): {}", busy_line(&busy));
            }
        }
        self.busy = Some(busy);
    }

    fn shut_down(&mut self) {
        self.splitter.undo(&mut self.sys);
        self.booster.restore(&mut self.sys);
        if let Ok(mut shared) = STATUS.lock() {
            *shared = None;
        }
    }
}

/// Roblox's VisualEngine, from the offsets saved on this PC. None when it can't be found.
fn visual_engine(process: &Process) -> Option<usize> {
    let feed = crate::offsets::read_saved()?;
    let offset = *crate::offsets::flatten(&feed).ok()?.get("VisualEnginePointer")?;
    let engine = process.read_ptr(process.base.checked_add(offset)?);
    process::is_user_pointer(engine).then_some(engine)
}
