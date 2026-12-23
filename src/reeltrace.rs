// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Reel traces: the fish and bar position of every tick of a reel, one CSV file per reel in `reels/`, so a
//! real reel can be looked at and replayed. Only the newest `KEPT` files stay.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::explorer::DUMPS_DIR;
use crate::fishing::TRACE_HEADER;

const FOLDER: &str = "reels";
/// Trace files kept; older ones are deleted.
const KEPT: usize = 150;

/// Writes one reel's rows as `reels/reel-<time>-<caught|lost>.csv` and deletes the oldest files past `KEPT`.
/// `stamp` is the local time as "2026-12-17 14:03:09.120".
pub fn write(dir: &Path, stamp: &str, caught: bool, rows: &[String]) -> io::Result<PathBuf> {
    let folder = dir.join(FOLDER);
    let path = write_rows(&folder, stamp, if caught { "caught" } else { "lost" }, rows)?;
    prune(&folder)?;
    Ok(path)
}

/// The sub-folder of `reels/` that keeps every reel that broke its Perfect Catch or missed a Noiseform strike.
/// Nothing in it is ever deleted.
const MISSES: &str = "misses";

/// Writes one reel that went wrong as `reels/misses/reel-<time>-<what>.csv`, kept for good.
pub fn write_miss(dir: &Path, stamp: &str, what: &str, rows: &[String]) -> io::Result<PathBuf> {
    write_rows(&dir.join(FOLDER).join(MISSES), stamp, what, rows)
}

/// Whether the fish left the bar after the reel's first `PERFECT_GRACE_MS`: the Perfect Catch is gone.
pub fn perfect_broken(rows: &[String]) -> bool {
    rows.iter().any(|row| {
        let cells: Vec<f32> = row.split(',').take(4).filter_map(|cell| cell.trim().parse().ok()).collect();
        let [ms, fish, bar, width] = cells[..] else { return false };
        ms >= PERFECT_GRACE_MS && (fish - bar).abs() > width / 2.0 + PERFECT_SLACK
    })
}

/// The reel's opening, while the bar settles, does not count against the Perfect Catch.
const PERFECT_GRACE_MS: f32 = 500.0;
/// Reads are a tick old: a fish this close past the bar's edge still counts as in it.
const PERFECT_SLACK: f32 = 0.005;

fn write_rows(folder: &Path, stamp: &str, what: &str, rows: &[String]) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let time: String = stamp.chars().take(19).map(|c| if c.is_ascii_digit() { c } else { '-' }).collect();
    let path = folder.join(format!("reel-{time}-{what}.csv"));
    let mut text = String::with_capacity(rows.len() * 48 + TRACE_HEADER.len() + 1);
    text.push_str(TRACE_HEADER);
    text.push('\n');
    for row in rows {
        text.push_str(row);
        text.push('\n');
    }
    let path = if text.len() > GZIP_ABOVE {
        let zipped = path.with_extension("csv.gz");
        fs::write(&zipped, gzip(text.as_bytes())?)?;
        zipped
    } else {
        fs::write(&path, text)?;
        path
    };
    Ok(path)
}

/// A trace over this many bytes is written compressed.
const GZIP_ABOVE: usize = 1024 * 1024;

/// `bytes` as a gzip stream.
fn gzip(bytes: &[u8]) -> io::Result<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// Snapshot files kept in the dumps folder; older ones are deleted.
const SNAPSHOTS_KEPT: usize = 200;
/// When, counted from the start of a reel, its GUI is written down: at the start and then every three seconds.
pub const SNAPSHOT_TIMES: [Duration; 4] = [Duration::ZERO, Duration::from_secs(3), Duration::from_secs(6), Duration::from_secs(9)];

/// Which snapshots of the reel under way are still to be taken.
#[derive(Debug, Default)]
pub struct SnapshotSchedule {
    started: Option<(Instant, String)>,
    next: usize,
}

impl SnapshotSchedule {
    /// A reel starts at `now`; `stamp` is the local time as "2026-12-17 14:03:09.120".
    pub fn begin(&mut self, now: Instant, stamp: &str) {
        self.started = Some((now, file_time(stamp)));
        self.next = 0;
    }

    /// The reel is over.
    pub fn end(&mut self) {
        self.started = None;
    }

    /// The snapshot due at `now` as its number and the reel's start time, if one is. A snapshot that is late
    /// takes the place of the ones it missed, so a slow tick never makes several in a row.
    pub fn due(&mut self, now: Instant) -> Option<(usize, String)> {
        let (started, stamp) = self.started.as_ref()?;
        let elapsed = now.saturating_duration_since(*started);
        let passed = SNAPSHOT_TIMES.iter().rposition(|at| elapsed >= *at)?;
        if passed < self.next {
            return None;
        }
        self.next = passed + 1;
        Some((passed, stamp.clone()))
    }
}

/// "2026-12-17 14:03:09.120" as "2026-12-17-14-03-09", safe in a file name and sorting by time.
fn file_time(stamp: &str) -> String {
    stamp.chars().take(19).map(|c| if c.is_ascii_digit() { c } else { '-' }).collect()
}

/// Writes one reel snapshot as `dumps/reel-<time>-<number>.txt` below `dir` and deletes the oldest snapshots
/// past `SNAPSHOTS_KEPT`.
pub fn write_snapshot(dir: &Path, time: &str, number: usize, text: &str) -> io::Result<PathBuf> {
    let folder = dir.join(DUMPS_DIR);
    fs::create_dir_all(&folder)?;
    let path = folder.join(format!("reel-{time}-{number}.txt.gz"));
    fs::write(&path, gzip(text.as_bytes())?)?;
    prune_snapshots(&folder)?;
    Ok(path)
}

fn prune_snapshots(folder: &Path) -> io::Result<()> {
    let mut names = named_files(folder, "reel-", ".txt.gz")?;
    names.sort();
    let extra = names.len().saturating_sub(SNAPSHOTS_KEPT);
    for old in &names[..extra] {
        fs::remove_file(old)?;
    }
    Ok(())
}

/// The files in `folder` whose names start with `start` and end with `end`.
fn named_files(folder: &Path, start: &str, end: &str) -> io::Result<Vec<PathBuf>> {
    let files = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(start) && name.ends_with(end)))
        .collect();
    Ok(files)
}

/// The newest file of `named_files`; the names sort by time. None when there is none.
fn newest(folder: &Path, start: &str, end: &str) -> Option<PathBuf> {
    named_files(folder, start, end).ok()?.into_iter().max()
}

/// The lines for a bug report that name the newest reel trace and the newest reel snapshot below `dir`,
/// paths only. Empty when there are none.
pub fn report_lines(dir: &Path) -> Vec<String> {
    let traces = dir.join(FOLDER);
    let trace = newest(&traces, "reel-", ".csv").into_iter().chain(newest(&traces, "reel-", ".csv.gz")).max().map(|path| format!("Newest reel trace: {}", path.display()));
    let snapshot = newest(&dir.join(DUMPS_DIR), "reel-", ".txt.gz").map(|path| format!("Newest reel snapshot: {}", path.display()));
    trace.into_iter().chain(snapshot).collect()
}

/// Deletes the oldest traces past `KEPT`. The names sort by time.
fn prune(folder: &Path) -> io::Result<()> {
    let mut names = named_files(folder, "reel-", ".csv")?;
    names.extend(named_files(folder, "reel-", ".csv.gz")?);
    names.sort();
    let extra = names.len().saturating_sub(KEPT);
    for old in &names[..extra] {
        fs::remove_file(old)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fish_past_the_bar_after_the_opening_breaks_the_perfect_catch() {
        let row = |ms: u32, fish: f32, bar: f32| format!("{ms},{fish:.4},{bar:.4},0.3000,1,1,0.5,0.5,50.0");
        let inside = [row(0, 0.9, 0.2), row(600, 0.60, 0.5), row(900, 0.40, 0.5)];
        assert!(!perfect_broken(&inside), "the opening and a fish inside the bar keep it");
        let out = [row(600, 0.5, 0.5), row(700, 0.70, 0.5)];
        assert!(perfect_broken(&out));
        assert!(!perfect_broken(&["ms,fish".to_string(), String::new()]));
    }

    #[test]
    fn missed_reels_are_kept_in_their_own_folder_and_never_pruned() {
        let dir = std::env::temp_dir().join(format!("fisch-macro-misses-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let rows = vec!["0,0.5000,0.5000,0.3000,0,1,0.5000,0.5000,".to_string()];
        for second in 0..KEPT + 5 {
            write_miss(&dir, &format!("2026-12-21 03:{:02}:{:02}.000", second / 60, second % 60), "strike", &rows).expect("written");
        }
        let path = write_miss(&dir, "2026-12-21 04:00:00.000", "perfect", &rows).expect("written");
        assert!(path.ends_with("reel-2026-12-21-04-00-00-perfect.csv"));
        write(&dir, "2026-12-21 04:00:01.000", true, &rows).expect("written");
        assert_eq!(fs::read_dir(dir.join(FOLDER).join(MISSES)).expect("folder").count(), KEPT + 6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_trace_is_written_with_its_header_and_old_ones_are_pruned() {
        let dir = std::env::temp_dir().join(format!("fisch-macro-reeltrace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let rows = vec!["0,0.5000,0.5000,0.3000,0,1,0.5000,0.5000,".to_string()];
        let path = write(&dir, "2026-12-18 19:20:48.081", true, &rows).expect("written");
        assert!(path.ends_with("reel-2026-12-18-19-20-48-caught.csv"));
        let text = fs::read_to_string(&path).expect("read");
        assert!(text.starts_with(TRACE_HEADER) && text.ends_with(&format!("{}\n", rows[0])));
        for second in 0..KEPT + 5 {
            write(&dir, &format!("2026-12-18 20:{:02}:{:02}.000", second / 60, second % 60), false, &rows).expect("written");
        }
        assert_eq!(fs::read_dir(dir.join(FOLDER)).expect("folder").count(), KEPT);
        assert!(!path.exists(), "the oldest trace is pruned");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshots_are_due_at_the_start_and_at_three_six_and_nine_seconds() {
        let start = Instant::now();
        let mut schedule = SnapshotSchedule::default();
        assert_eq!(schedule.due(start), None, "no reel yet");
        schedule.begin(start, "2026-12-18 19:20:48.081");
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!(schedule.due(at(0)), Some((0, "2026-12-18-19-20-48".to_string())));
        assert_eq!(schedule.due(at(2_999)), None);
        assert_eq!(schedule.due(at(3_000)).map(|due| due.0), Some(1));
        assert_eq!(schedule.due(at(3_100)), None, "each is taken once");
        assert_eq!(schedule.due(at(6_500)).map(|due| due.0), Some(2));
        assert_eq!(schedule.due(at(9_000)).map(|due| due.0), Some(3));
        assert_eq!(schedule.due(at(30_000)), None, "four in all");
        schedule.begin(at(40_000), "2026-12-18 19:21:30.000");
        assert_eq!(schedule.due(at(40_000)).map(|due| due.0), Some(0));
        schedule.end();
        assert_eq!(schedule.due(at(50_000)), None, "the reel is over");
    }

    #[test]
    fn a_snapshot_reads_back_as_the_text_written_and_a_big_trace_is_compressed() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("fisch-macro-reelgz-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let text = "reel [ScreenGui] visible=true\n  bar [Frame]\n";
        let path = write_snapshot(&dir, "2026-12-18-19-00-00", 2, text).expect("written");
        let mut back = String::new();
        flate2::read::GzDecoder::new(fs::File::open(&path).unwrap()).read_to_string(&mut back).unwrap();
        assert_eq!(back, text);
        let rows = vec!["0,0.5000,0.5000,0.3000,0,1,0.5000,0.5000,".to_string(); GZIP_ABOVE / 40 + 1];
        let big = write(&dir, "2026-12-18 19:20:48.081", false, &rows).expect("trace");
        assert!(big.to_string_lossy().ends_with("lost.csv.gz"), "{big:?}");
        let mut csv = String::new();
        flate2::read::GzDecoder::new(fs::File::open(&big).unwrap()).read_to_string(&mut csv).unwrap();
        assert!(csv.starts_with(TRACE_HEADER) && csv.lines().count() == rows.len() + 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_late_snapshot_takes_the_place_of_the_ones_it_missed() {
        let start = Instant::now();
        let mut schedule = SnapshotSchedule::default();
        schedule.begin(start, "2026-12-18 19:20:48.081");
        assert_eq!(schedule.due(start + Duration::from_millis(7_000)).map(|due| due.0), Some(2));
        assert_eq!(schedule.due(start + Duration::from_millis(7_100)), None);
    }

    #[test]
    fn only_the_newest_forty_snapshots_stay_and_the_report_names_the_newest_files() {
        let dir = std::env::temp_dir().join(format!("fisch-macro-reelsnap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(report_lines(&dir).is_empty());
        let first = write_snapshot(&dir, "2026-12-18-19-00-00", 0, "reel [ScreenGui]\n").expect("written");
        assert!(first.ends_with("reel-2026-12-18-19-00-00-0.txt.gz"));
        fs::write(dir.join(DUMPS_DIR).join("watched_other.txt"), "kept").expect("other dump");
        for second in 0..SNAPSHOTS_KEPT + 5 {
            write_snapshot(&dir, &format!("2026-12-18-20-{:02}-{:02}", second / 60, second % 60), 1, "x").expect("written");
        }
        let kept = named_files(&dir.join(DUMPS_DIR), "reel-", ".txt.gz").expect("folder").len();
        assert_eq!(kept, SNAPSHOTS_KEPT);
        assert!(!first.exists(), "the oldest snapshot is pruned");
        assert!(dir.join(DUMPS_DIR).join("watched_other.txt").exists(), "other dumps stay");
        write(&dir, "2026-12-18 19:20:48.081", true, &["0,0".to_string()]).expect("trace");
        let lines = report_lines(&dir);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("Newest reel trace: ") && lines[0].ends_with("caught.csv"), "{lines:?}");
        assert!(lines[1].starts_with("Newest reel snapshot: ") && lines[1].ends_with(&format!("20-{:02}-{:02}-1.txt.gz", (SNAPSHOTS_KEPT + 4) / 60, (SNAPSHOTS_KEPT + 4) % 60)), "{lines:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
