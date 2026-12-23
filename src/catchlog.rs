// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CATCH_FILE: &str = "catches.csv";
/// Every catch of the session that is kept in memory for the GUI.
pub const RECENT_LIMIT: usize = 500;
const UNKNOWN: &str = "?";

/// What is known about the fish of one catch. None is "not read" and is written as "?".
/// An empty text is "read, and there was none".
#[derive(Default, Clone)]
pub struct FishInfo {
    pub name: Option<String>,
    pub weight: Option<String>,
    /// The catch chance as the game shows it: "0.77%" or "1/174,878".
    pub chance: Option<String>,
    /// The reel's special traits, joined with spaces.
    pub mutation: Option<String>,
}

impl FishInfo {
    /// Each special trait on its own.
    pub fn traits(&self) -> impl Iterator<Item = &str> {
        self.mutation.as_deref().unwrap_or_default().split_whitespace()
    }
}

/// Time from the bite to the reel GUI, with the shake mode used ("Enter" or "Click").
#[derive(Clone)]
pub struct Shake {
    pub mode: String,
    pub duration: Duration,
}

#[derive(Clone)]
pub struct CatchRecord {
    pub timestamp: String,
    pub fish: FishInfo,
    pub duration: Duration,
    pub success: bool,
    pub config: String,
    pub rod: Option<String>,
    pub shake: Option<Shake>,
}

pub fn csv_header() -> &'static str {
    "timestamp,fish,mutation,weight,chance,duration_s,result,config,rod,shake_mode,shake_s"
}

pub fn to_csv_line(record: &CatchRecord) -> String {
    let result = if record.success { "caught" } else { "lost" };
    let shake_mode = record.shake.as_ref().map_or(UNKNOWN.to_string(), |s| csv_field(&s.mode));
    let shake_s = record.shake.as_ref().map_or(UNKNOWN.to_string(), |s| seconds(s.duration));
    [
        csv_field(&record.timestamp),
        csv_field(or_unknown(&record.fish.name)),
        csv_field(or_unknown(&record.fish.mutation)),
        csv_field(or_unknown(&record.fish.weight)),
        csv_field(or_unknown(&record.fish.chance)),
        seconds(record.duration),
        result.to_string(),
        csv_field(&record.config),
        csv_field(or_unknown(&record.rod)),
        shake_mode,
        shake_s,
    ]
    .join(",")
}

pub fn append(dir: &Path, record: &CatchRecord) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    set_aside_other_columns(dir)?;
    let mut file = OpenOptions::new().create(true).append(true).open(dir.join(CATCH_FILE))?;
    if file.metadata()?.len() == 0 {
        writeln!(file, "{}", csv_header())?;
    }
    writeln!(file, "{}", to_csv_line(record))
}

/// A catch file whose first line is not today's header was written with other columns. It is moved aside,
/// so the next row starts a new file with today's header.
fn set_aside_other_columns(dir: &Path) -> io::Result<()> {
    let path = dir.join(CATCH_FILE);
    let Ok(file) = File::open(&path) else { return Ok(()) };
    let mut first = String::new();
    BufReader::new(file).read_line(&mut first)?;
    if first.is_empty() || first.trim_end() == csv_header() {
        return Ok(());
    }
    fs::rename(&path, free_old_name(dir))
}

/// The first of `catches.old.csv`, `catches.old.2.csv`, ... that does not exist yet.
fn free_old_name(dir: &Path) -> PathBuf {
    let name = |number: u32| match number {
        1 => "catches.old.csv".to_string(),
        _ => format!("catches.old.{number}.csv"),
    };
    (1..).map(|number| dir.join(name(number))).find(|path| !path.exists()).unwrap_or_else(|| dir.join(name(1)))
}

/// Newest catches first, capped at `RECENT_LIMIT`. The list is shared with the GUI and copied only when it changes.
#[derive(Default)]
pub struct RecentCatches {
    rows: Arc<Vec<CatchRecord>>,
}

impl RecentCatches {
    pub fn push(&mut self, record: CatchRecord) {
        let rows = Arc::make_mut(&mut self.rows);
        rows.insert(0, record);
        rows.truncate(RECENT_LIMIT);
    }

    /// The list, newest first, without copying the rows.
    #[cfg(test)]
    pub fn shared(&self) -> Arc<Vec<CatchRecord>> {
        Arc::clone(&self.rows)
    }
}

fn or_unknown(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or(UNKNOWN)
}

fn seconds(duration: Duration) -> String {
    format!("{:.2}", duration.as_secs_f64())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fisch-macro-catchlog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn sample(timestamp: &str) -> CatchRecord {
        CatchRecord {
            timestamp: timestamp.to_string(),
            fish: FishInfo::default(),
            duration: Duration::from_millis(1500),
            success: false,
            config: "Dynamic".to_string(),
            rod: None,
            shake: None,
        }
    }

    #[test]
    fn missing_fields_are_question_marks() {
        assert_eq!(to_csv_line(&sample("2026-03-07 09:05:01.042")), "2026-03-07 09:05:01.042,?,?,?,?,1.50,lost,Dynamic,?,?,?");
    }

    #[test]
    fn known_fields_and_shake_are_written() {
        let mut record = sample("t");
        record.success = true;
        record.fish = FishInfo { name: Some("Koi".into()), weight: Some("2.5kg".into()), chance: Some("1/2,000".into()), mutation: Some("Gold".into()) };
        record.rod = Some("Heavy".into());
        record.shake = Some(Shake { mode: "Click".into(), duration: Duration::from_millis(850) });
        assert_eq!(to_csv_line(&record), "t,Koi,Gold,2.5kg,\"1/2,000\",1.50,caught,Dynamic,Heavy,Click,0.85");
    }

    #[test]
    fn a_reel_with_no_traits_and_no_chance_writes_blanks_not_question_marks() {
        let mut record = sample("t");
        record.fish = FishInfo { name: Some("Koi".into()), weight: Some("2kg".into()), chance: Some(String::new()), mutation: Some(String::new()) };
        assert_eq!(to_csv_line(&record), "t,Koi,,2kg,,1.50,lost,Dynamic,?,?,?");
        assert_eq!(record.fish.traits().count(), 0);
        record.fish.mutation = Some("Shiny Sparkling".into());
        assert_eq!(record.fish.traits().collect::<Vec<_>>(), ["Shiny", "Sparkling"]);
    }

    #[test]
    fn commas_quotes_and_newlines_are_quoted() {
        let mut record = sample("t");
        record.fish.name = Some("Koi, \"Gold\"\nlarge".into());
        assert_eq!(to_csv_line(&record), "t,\"Koi, \"\"Gold\"\"\nlarge\",?,?,?,1.50,lost,Dynamic,?,?,?");
    }

    #[test]
    fn header_is_written_once() {
        let dir = scratch_dir("header");
        append(&dir, &sample("first")).unwrap();
        append(&dir, &sample("second")).unwrap();
        let text = fs::read_to_string(dir.join(CATCH_FILE)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], csv_header());
        assert!(lines[1].starts_with("first,"));
        assert!(lines[2].starts_with("second,"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_the_old_columns_is_moved_aside() {
        let dir = scratch_dir("old-columns");
        fs::create_dir_all(&dir).unwrap();
        let old = "timestamp,fish,mutation,weight,rarity,duration_s,result,config,rod,shake_mode,shake_s\nold,?,?,?,?,1.00,lost,Dynamic,?,?,?\n";
        fs::write(dir.join(CATCH_FILE), old).unwrap();
        append(&dir, &sample("first")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("catches.old.csv")).unwrap(), old);
        let text = fs::read_to_string(dir.join(CATCH_FILE)).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), [csv_header(), "first,?,?,?,?,1.50,lost,Dynamic,?,?,?"]);

        fs::write(dir.join(CATCH_FILE), old).unwrap();
        append(&dir, &sample("second")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("catches.old.csv")).unwrap(), old, "the first old file is kept");
        assert_eq!(fs::read_to_string(dir.join("catches.old.2.csv")).unwrap(), old);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_list_keeps_the_newest_five_hundred() {
        let mut recent = RecentCatches::default();
        let shared_before = recent.shared();
        for i in 0..RECENT_LIMIT + 5 {
            recent.push(sample(&format!("t{i}")));
        }
        let rows = recent.shared();
        let stamps: Vec<&str> = rows.iter().map(|r| r.timestamp.as_str()).collect();
        assert_eq!(stamps.len(), RECENT_LIMIT);
        assert_eq!(stamps[0], "t504");
        assert_eq!(stamps[RECENT_LIMIT - 1], "t5");
        assert!(shared_before.is_empty(), "a list already handed out does not change");
        assert_eq!(recent.shared().len(), RECENT_LIMIT);
    }
}
