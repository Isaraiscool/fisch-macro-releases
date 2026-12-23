// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};

use log::{Level, LevelFilter, Log, Metadata, Record};

/// Our crate's log target. Other crates (the GUI and graphics stack) only log warnings and errors.
const OWN_TARGET: &str = "fisch_macro";

fn keeps(level: Level, target: &str) -> bool {
    level <= Level::Warn || target.starts_with(OWN_TARGET)
}

const LOG_FILE: &str = "macro.log";
/// The full log is kept compressed as the newest of the old logs when it passes `MAX_LOG_BYTES`.
/// All logs together (the current one and the compressed old ones) stay under this many bytes: 1 GB, which with
/// deep logs on is several days of play. The oldest old logs are deleted first.
const LOG_BUDGET_BYTES: u64 = 1024 * 1024 * 1024;
/// The most old logs looked at, whatever their size.
const OLD_LOGS_MAX: u32 = 5000;

/// The name of the `n`th newest old log, 1 being the newest: "macro.old.1.log.gz".
fn old_log(n: u32) -> String {
    format!("macro.old.{n}.log.gz")
}

/// Moves every old log one place back (`macro.old.N.log.gz` becomes N+1), then deletes the oldest ones until the
/// old logs leave room under the budget for the current log and the one about to be compressed.
fn shift_old_logs(dir: &Path) {
    let count = (1..=OLD_LOGS_MAX).take_while(|&n| dir.join(old_log(n)).exists()).count() as u32;
    for n in (1..=count).rev() {
        let _ = fs::rename(dir.join(old_log(n)), dir.join(old_log(n + 1)));
    }
    prune_old_logs(dir, LOG_BUDGET_BYTES.saturating_sub(2 * MAX_LOG_BYTES));
}

/// Deletes the oldest old logs until the ones left add up to at most `budget` bytes.
fn prune_old_logs(dir: &Path, budget: u64) {
    let present: Vec<u32> = (1..=OLD_LOGS_MAX + 1).filter(|&n| dir.join(old_log(n)).exists()).collect();
    let size = |n: &u32| fs::metadata(dir.join(old_log(*n))).map_or(0, |meta| meta.len());
    let mut total: u64 = present.iter().map(size).sum();
    for n in present.iter().rev() {
        if total <= budget {
            break;
        }
        total = total.saturating_sub(size(n));
        let _ = fs::remove_file(dir.join(old_log(*n)));
    }
}
/// Where the full log waits, as it was, until a background thread has compressed it.
const STAGING_FILE: &str = "macro.rotating.log";
/// Deep logs (debug mode) write a line for every reel tick, so the log may grow to 20 MB before it is moved.
const MAX_LOG_BYTES: u64 = 20 * 1024 * 1024;
/// The log target of lines that come many times a second. They go to macro.log only, so they do not push the
/// lines a player and a bug report need out of the Log tab's memory.
pub const TRACE_TARGET: &str = "fisch_macro::trace";
/// Lines of this session kept in memory for the Log tab.
pub const RING_LIMIT: usize = 1000;
/// Where the time of day starts and ends in a timestamp ("2026-12-17 14:03:09.120").
const TIME_OF_DAY: std::ops::Range<usize> = 11..19;

/// One line our own crate logged, as macro.log has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Counts up from 1 in the order the lines were logged.
    pub seq: u64,
    pub timestamp: String,
    pub level: Level,
    pub message: String,
}

/// The newest `RING_LIMIT` log lines of this session.
pub struct LogRing {
    lines: VecDeque<LogLine>,
    last_seq: u64,
}

impl Default for LogRing {
    fn default() -> Self {
        Self::new()
    }
}

impl LogRing {
    pub const fn new() -> Self {
        LogRing { lines: VecDeque::new(), last_seq: 0 }
    }

    pub fn push(&mut self, timestamp: &str, level: Level, message: String) {
        self.last_seq += 1;
        if self.lines.len() == RING_LIMIT {
            self.lines.pop_front();
        }
        self.lines.push_back(LogLine { seq: self.last_seq, timestamp: timestamp.to_string(), level, message });
    }

    /// The lines logged after line number `seq`, oldest first.
    pub fn after(&self, seq: u64) -> Vec<LogLine> {
        self.lines.iter().filter(|line| line.seq > seq).cloned().collect()
    }
}

/// The logger pushes here; the Log tab copies new lines out. The tab never waits for the lock and holds it
/// only for that copy, so the logger is not held up.
static RING: Mutex<LogRing> = Mutex::new(LogRing::new());

/// This session's lines after line number `seq`. Empty while the logger is writing: the next call gets them.
pub fn lines_after(seq: u64) -> Vec<LogLine> {
    match RING.try_lock() {
        Ok(ring) => ring.after(seq),
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().after(seq),
        Err(TryLockError::WouldBlock) => Vec::new(),
    }
}

/// The "14:03:09" part of a timestamp, or the whole text when it is shorter.
pub fn time_of_day(timestamp: &str) -> &str {
    timestamp.get(TIME_OF_DAY).unwrap_or(timestamp)
}

use crate::win32::{GetLocalTime, WinSystemTime};

pub fn init(dir: &Path) -> Result<(), log::SetLoggerError> {
    let sink = match LogSink::open(dir) {
        Ok(sink) => Some(sink),
        Err(e) => {
            eprintln!("log file unavailable, logging to stderr: {e}");
            None
        }
    };
    log::set_boxed_logger(Box::new(FileLogger { sink: Mutex::new(sink) }))?;
    log::set_max_level(LevelFilter::Info);
    Ok(())
}

/// Debug mode logs every step; off, only what a player needs.
pub fn set_debug(on: bool) {
    log::set_max_level(if on { LevelFilter::Debug } else { LevelFilter::Info });
}

pub fn local_timestamp() -> String {
    let mut now = WinSystemTime::default();
    unsafe { GetLocalTime(&mut now) };
    format_timestamp(&now)
}

pub fn format_timestamp(now: &WinSystemTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.year, now.month, now.day, now.hour, now.minute, now.second, now.milliseconds
    )
}

pub fn should_rotate(len: u64) -> bool {
    len > MAX_LOG_BYTES
}

fn format_line(timestamp: &str, level: Level, message: &str) -> String {
    format!("{timestamp} {level} {message}")
}

fn open_append(dir: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(dir.join(LOG_FILE))
}

struct LogSink {
    dir: PathBuf,
    file: Option<File>,
    written: u64,
    /// The thread compressing the last full log, while it does.
    compressing: Option<std::thread::JoinHandle<()>>,
}

/// Compresses `from` into `to` (through a temporary file, so `to` is never half written) and deletes `from`.
fn gzip_file(from: &Path, to: &Path) -> io::Result<()> {
    let temporary = to.with_extension("gz.tmp");
    let mut input = File::open(from)?;
    let mut encoder = flate2::write::GzEncoder::new(File::create(&temporary)?, flate2::Compression::default());
    io::copy(&mut input, &mut encoder)?;
    encoder.finish()?.sync_all()?;
    fs::rename(&temporary, to)?;
    fs::remove_file(from)
}

impl LogSink {
    fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let file = open_append(dir)?;
        let written = file.metadata()?.len();
        Ok(Self { dir: dir.to_path_buf(), file: Some(file), written, compressing: None })
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if should_rotate(self.written) {
            self.rotate()?;
        }
        let file = self.file.as_mut().ok_or_else(|| io::Error::other("log file is closed"))?;
        writeln!(file, "{line}")?;
        self.written += line.len() as u64 + 1;
        Ok(())
    }

    /// Moves the full log aside and starts a new one; a background thread compresses the old one to
    /// `old_log(1)` (the older ones move back, the 12th is dropped), so logging never waits for it. When the move fails, or the last compression is still
    /// running, the same file is written on and the move is tried again after another `MAX_LOG_BYTES`.
    fn rotate(&mut self) -> io::Result<()> {
        if self.compressing.as_ref().is_some_and(|thread| !thread.is_finished()) {
            self.written = 0;
            return Ok(());
        }
        self.file = None;
        let staged = self.dir.join(STAGING_FILE);
        let moved = fs::rename(self.dir.join(LOG_FILE), &staged);
        self.file = Some(open_append(&self.dir)?);
        self.written = 0;
        match moved {
            Ok(()) => {
                let dir = self.dir.clone();
                self.compressing = Some(std::thread::spawn(move || {
                    shift_old_logs(&dir);
                    let target = dir.join(old_log(1));
                    if let Err(error) = gzip_file(&staged, &target) {
                        eprintln!("old log could not be compressed: {error}");
                    }
                }));
            }
            Err(error) => eprintln!("log file could not be rotated: {error}"),
        }
        Ok(())
    }

    /// Waits for the compression of the last full log, if one runs. For tests.
    #[cfg(test)]
    fn wait_for_compression(&mut self) {
        if let Some(thread) = self.compressing.take() {
            let _ = thread.join();
        }
    }
}

struct FileLogger {
    sink: Mutex<Option<LogSink>>,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        keeps(metadata.level(), metadata.target())
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let timestamp = local_timestamp();
        let message = record.args().to_string();
        let line = format_line(&timestamp, record.level(), &message);
        if record.target().starts_with(OWN_TARGET) && record.target() != TRACE_TARGET {
            RING.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(&timestamp, record.level(), message);
        }
        let mut sink = self.sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let written = sink.as_mut().map(|s| s.write_line(&line));
        if !matches!(written, Some(Ok(()))) {
            eprintln!("{line}");
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {

    #[test]
    fn other_crates_only_log_warnings() {
        assert!(keeps(Level::Info, "fisch_macro::worker"));
        assert!(!keeps(Level::Info, "wgpu_core::instance"));
        assert!(keeps(Level::Warn, "wgpu_core::instance"));
    }

    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fisch-macro-applog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn sample_time() -> WinSystemTime {
        WinSystemTime { year: 2026, month: 3, day: 7, hour: 9, minute: 5, second: 1, milliseconds: 42, ..Default::default() }
    }

    #[test]
    fn system_time_struct_is_sixteen_bytes() {
        assert_eq!(std::mem::size_of::<WinSystemTime>(), 16);
    }

    #[test]
    fn timestamp_pads_every_field() {
        assert_eq!(format_timestamp(&sample_time()), "2026-03-07 09:05:01.042");
    }

    #[test]
    fn line_is_timestamp_level_message() {
        assert_eq!(format_line("2026-03-07 09:05:01.042", Level::Info, "started"), "2026-03-07 09:05:01.042 INFO started");
    }

    #[test]
    fn the_ring_keeps_the_newest_thousand_lines() {
        let mut ring = LogRing::new();
        for i in 0..RING_LIMIT + 7 {
            ring.push("2026-03-07 09:05:01.042", Level::Info, format!("line {i}"));
        }
        let all = ring.after(0);
        assert_eq!(all.len(), RING_LIMIT);
        assert_eq!(all[0].message, "line 7");
        assert_eq!(all[0].seq, 8);
        assert_eq!(all[RING_LIMIT - 1].message, "line 1006");
    }

    #[test]
    fn only_lines_after_the_given_number_are_copied() {
        let mut ring = LogRing::new();
        ring.push("t", Level::Info, "first".into());
        ring.push("t", Level::Warn, "second".into());
        ring.push("t", Level::Info, "third".into());
        let new: Vec<String> = ring.after(1).into_iter().map(|line| line.message).collect();
        assert_eq!(new, ["second", "third"]);
        assert_eq!(ring.after(1)[0].level, Level::Warn);
        assert!(ring.after(3).is_empty());
    }

    #[test]
    fn time_of_day_is_cut_from_a_full_timestamp() {
        assert_eq!(time_of_day("2026-12-17 14:03:09.120"), "14:03:09");
        assert_eq!(time_of_day("14:03"), "14:03");
    }

    #[test]
    fn the_log_is_moved_to_the_old_log_name_past_twenty_megabytes() {
        assert_eq!(MAX_LOG_BYTES, 20 * 1024 * 1024);
        assert_eq!(old_log(1), "macro.old.1.log.gz");
    }

    #[test]
    fn trace_lines_are_kept_but_stay_out_of_the_ring() {
        assert!(keeps(Level::Debug, TRACE_TARGET));
        assert!(TRACE_TARGET.starts_with(OWN_TARGET));
    }

    #[test]
    fn rotation_starts_only_past_twenty_megabytes() {
        assert!(!should_rotate(MAX_LOG_BYTES));
        assert!(should_rotate(MAX_LOG_BYTES + 1));
    }

    #[test]
    fn a_failed_rotation_keeps_writing_to_the_same_log() {
        let dir = scratch_dir("rotate-fails");
        let mut sink = LogSink::open(&dir).unwrap();
        sink.write_line("first").unwrap();
        // A folder with a file in it sits where the old log should wait, so the move fails.
        fs::create_dir_all(dir.join(STAGING_FILE)).unwrap();
        fs::write(dir.join(STAGING_FILE).join("keep"), "x").unwrap();
        sink.written = MAX_LOG_BYTES + 1;
        sink.write_line("second").unwrap();
        sink.write_line("third").unwrap();
        assert_eq!(fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "first\nsecond\nthird\n");
        let _ = fs::remove_dir_all(&dir);
    }

    fn gunzip(path: &Path) -> String {
        let mut text = String::new();
        io::Read::read_to_string(&mut flate2::read::GzDecoder::new(File::open(path).unwrap()), &mut text).unwrap();
        text
    }

    #[test]
    fn rotation_compresses_the_old_log_and_shifts_the_older_ones_back() {
        let dir = scratch_dir("rotate");
        let mut sink = LogSink::open(&dir).unwrap();
        sink.write_line("first").unwrap();
        sink.written = MAX_LOG_BYTES + 1;
        sink.write_line("second").unwrap();
        sink.wait_for_compression();
        assert_eq!(gunzip(&dir.join(old_log(1))), "first\n");
        assert_eq!(fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "second\n");
        assert!(!dir.join(STAGING_FILE).exists(), "the staged copy is gone");
        sink.written = MAX_LOG_BYTES + 1;
        sink.write_line("third").unwrap();
        sink.wait_for_compression();
        assert_eq!(gunzip(&dir.join(old_log(1))), "second\n");
        assert_eq!(gunzip(&dir.join(old_log(2))), "first\n");
        assert_eq!(fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "third\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_logs_shift_back_and_the_oldest_go_once_past_the_budget() {
        let dir = scratch_dir("rotate-budget");
        let mut sink = LogSink::open(&dir).unwrap();
        for round in 0..5 {
            sink.written = MAX_LOG_BYTES + 1;
            sink.write_line(&format!("log {round}")).unwrap();
            sink.wait_for_compression();
        }
        for n in 1..=4 {
            assert_eq!(gunzip(&dir.join(old_log(n))), format!("log {}\n", 4 - n), "old log {n}");
        }
        let small = fs::metadata(dir.join(old_log(1))).unwrap().len();
        prune_old_logs(&dir, small * 2);
        assert!(dir.join(old_log(2)).exists() && !dir.join(old_log(3)).exists(), "the oldest are deleted first");
        let _ = fs::remove_dir_all(&dir);
    }
}
