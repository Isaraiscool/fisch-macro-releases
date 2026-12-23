// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::SystemTime;

const JOINING_MARK: &str = "[FLog::Output] ! Joining game '";
const JOIN_LOAD_MARK: &str = "[FLog::GameJoinLoadTime] Report game_join_loadtime:";
const DISCONNECT_MARK: &str = "[DFLog::NetworkClient] Client:Disconnect";
const VERSION_MARK: &str = "version response:";
const VERSION_KEY: &str = "\"clientVersionUpload\":\"";
const VERSION_PREFIX: &str = "version-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    Joining { job_id: String, place_id: u64, ip: String },
    JoinLoaded { place_id: u64, universe_id: u64 },
    Disconnected,
    ClientVersion { version_hash: String },
}

/// Reads one Roblox log line. Substring based, so any timestamp prefix is ignored.
pub fn parse_line(line: &str) -> Option<LogEvent> {
    if let Some((_, rest)) = line.split_once(JOINING_MARK) {
        return parse_joining(rest);
    }
    if line.contains(JOIN_LOAD_MARK) {
        return parse_join_loaded(line);
    }
    if line.contains(DISCONNECT_MARK) {
        return Some(LogEvent::Disconnected);
    }
    if line.contains(VERSION_MARK) {
        return parse_version(line);
    }
    None
}

/// The newest player log: `*_Player_*_last.log`, never a crash handler log.
pub fn pick_newest_log(files: &[(String, SystemTime)]) -> Option<&str> {
    files
        .iter()
        .filter(|(name, _)| is_player_log(name))
        .max_by_key(|(_, modified)| *modified)
        .map(|(name, _)| name.as_str())
}

/// Follows the newest player log of any of its folders. Only lines appended since the last call are returned.
pub struct LogFollower {
    dirs: Vec<PathBuf>,
    file: Option<PathBuf>,
    offset: u64,
    pending: Vec<u8>,
}

impl LogFollower {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            dirs,
            file: None,
            offset: 0,
            pending: Vec::new(),
        }
    }

    /// Reads the newest log from its start, once. Disconnected lines are dropped: they are stale
    /// and must never stop a run.
    pub fn history(&mut self) -> Vec<LogEvent> {
        let Some(path) = self.newest_path() else {
            return Vec::new();
        };
        self.start(path);
        self.read_new()
            .into_iter()
            .filter(|event| *event != LogEvent::Disconnected)
            .collect()
    }

    /// New events since the last call. Switches to a newer log and reads it from the start.
    pub fn poll(&mut self) -> Vec<LogEvent> {
        let Some(path) = self.newest_path() else {
            return Vec::new();
        };
        if self.file.as_ref() != Some(&path) {
            self.start(path);
        }
        self.read_new()
    }

    fn start(&mut self, path: PathBuf) {
        self.file = Some(path);
        self.offset = 0;
        self.pending.clear();
    }

    fn newest_path(&self) -> Option<PathBuf> {
        let mut newest: Option<(PathBuf, SystemTime)> = None;
        for dir in &self.dirs {
            let Ok(entries) = fs::read_dir(dir) else { continue };
            let files: Vec<(String, SystemTime)> = entries
                .filter_map(Result::ok)
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    let modified = entry.metadata().ok()?.modified().ok()?;
                    Some((name, modified))
                })
                .collect();
            let Some(name) = pick_newest_log(&files) else { continue };
            let modified = files.iter().find(|(file, _)| file == name).map(|(_, modified)| *modified)?;
            if newest.as_ref().is_none_or(|(_, best)| modified > *best) {
                newest = Some((dir.join(name), modified));
            }
        }
        newest.map(|(path, _)| path)
    }

    fn read_new(&mut self) -> Vec<LogEvent> {
        let Some(path) = self.file.clone() else {
            return Vec::new();
        };
        let Ok(mut file) = fs::File::open(&path) else {
            return Vec::new();
        };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else {
            return Vec::new();
        };
        if len < self.offset {
            self.offset = 0;
            self.pending.clear();
        }
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(self.offset)).is_err()
            || file.read_to_end(&mut bytes).is_err()
        {
            return Vec::new();
        }
        self.offset += bytes.len() as u64;
        self.pending.extend_from_slice(&bytes);
        let Some(end) = self.pending.iter().rposition(|&byte| byte == b'\n') else {
            return Vec::new();
        };
        let complete: Vec<u8> = self.pending.drain(..=end).collect();
        String::from_utf8_lossy(&complete)
            .lines()
            .filter_map(parse_line)
            .collect()
    }
}

fn is_player_log(name: &str) -> bool {
    name.contains("_Player_") && name.ends_with("_last.log") && !name.contains("CrashHandler")
}

/// Text after the job id quote: ` place <placeId> at <ip>`.
fn parse_joining(rest: &str) -> Option<LogEvent> {
    let (job_id, tail) = rest.split_once('\'')?;
    let (place, ip) = tail.strip_prefix(" place ")?.split_once(" at ")?;
    let place_id = place.trim().parse().ok()?;
    let ip = ip.trim();
    if job_id.is_empty() || ip.is_empty() {
        return None;
    }
    Some(LogEvent::Joining {
        job_id: job_id.to_string(),
        place_id,
        ip: ip.to_string(),
    })
}

fn parse_join_loaded(line: &str) -> Option<LogEvent> {
    Some(LogEvent::JoinLoaded {
        place_id: number_after(line, "placeid:")?,
        universe_id: number_after(line, "universeid:")?,
    })
}

fn parse_version(line: &str) -> Option<LogEvent> {
    let (_, rest) = line.split_once(VERSION_KEY)?;
    let (hash, _) = rest.split_once('"')?;
    if hash.len() <= VERSION_PREFIX.len() || !hash.starts_with(VERSION_PREFIX) {
        return None;
    }
    Some(LogEvent::ClientVersion {
        version_hash: hash.to_string(),
    })
}

fn number_after(line: &str, key: &str) -> Option<u64> {
    let (_, rest) = line.split_once(key)?;
    let end = rest
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    const JOIN_LINE: &str = "2026-12-16T06:22:13.250Z,1.5,ab12cd34 [FLog::Output] ! Joining game '6f1e2d3c-4b5a-4968-8777-665544332211' place 2395 at 203.0.113.7";
    const LOAD_LINE: &str = "2026-12-16T06:22:14.910Z,2.9,ab12cd35 [FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:2395, join_time:0.74, universeid:4242, referral_page:, clienttime:17974021";
    const DISCONNECT_LINE: &str = "2026-12-16T06:40:00.001Z,1180.2,ab12cd36 [DFLog::NetworkClient] Client:Disconnect";
    const VERSION_LINE: &str = "2026-12-16T06:22:00.100Z,0.1,ab12cd33 version response: {\"version\":\"0.751.0.7511591\",\"clientVersionUpload\":\"version-dd5930ab197f4590\",\"bootstrapperVersion\":\"x\"}";

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn parses_the_four_sample_lines() {
        assert_eq!(
            parse_line(JOIN_LINE),
            Some(LogEvent::Joining {
                job_id: "6f1e2d3c-4b5a-4968-8777-665544332211".into(),
                place_id: 2395,
                ip: "203.0.113.7".into(),
            })
        );
        assert_eq!(
            parse_line(LOAD_LINE),
            Some(LogEvent::JoinLoaded { place_id: 2395, universe_id: 4242 })
        );
        assert_eq!(parse_line(DISCONNECT_LINE), Some(LogEvent::Disconnected));
        assert_eq!(
            parse_line(VERSION_LINE),
            Some(LogEvent::ClientVersion { version_hash: "version-dd5930ab197f4590".into() })
        );
    }

    #[test]
    fn ignores_unrelated_and_incomplete_lines() {
        assert_eq!(parse_line("2026-12-16T06:22:13Z [FLog::Network] heartbeat"), None);
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("[FLog::Output] ! Joining game 'abc' place x at 1.2.3.4"), None);
        assert_eq!(parse_line("[FLog::Output] ! Joining game '' place 1 at 1.2.3.4"), None);
        assert_eq!(parse_line("[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:9"), None);
        assert_eq!(parse_line("version response: {\"clientVersionUpload\":\"other-1\"}"), None);
        assert_eq!(parse_line("version response: {\"clientVersionUpload\":\"version-\"}"), None);
    }

    #[test]
    fn newest_player_log_wins_and_crash_logs_are_skipped() {
        let files = vec![
            ("0.751.0.7511591_20261216T050000Z_Player_AAAAA_last.log".to_string(), at(100)),
            ("0.751.0.7511591_20261216T060000Z_Player_BBBBB_last.log".to_string(), at(300)),
            ("0.751.0.7511591_20261216T070000Z_Player_62372_CrashHandler_last.log".to_string(), at(500)),
            ("notes.txt".to_string(), at(900)),
        ];
        assert_eq!(
            pick_newest_log(&files),
            Some("0.751.0.7511591_20261216T060000Z_Player_BBBBB_last.log")
        );
        assert_eq!(pick_newest_log(&files[2..]), None);
        assert_eq!(pick_newest_log(&[]), None);
    }

    fn write_log(path: &Path, lines: &[&str], modified: SystemTime) {
        let mut file = fs::File::create(path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        file.set_modified(modified).unwrap();
    }

    fn append_log(path: &Path, text: &str) {
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn follower_reads_history_then_appends_then_switches_files() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("fisch-macro-robloxlog-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let now = SystemTime::now();
        let older = dir.join("0.751.0.7511591_20261216T050000Z_Player_AAAAA_last.log");
        write_log(&older, &[VERSION_LINE, JOIN_LINE, LOAD_LINE, DISCONNECT_LINE], now - Duration::from_secs(3600));

        let mut follower = LogFollower::new(vec![dir.clone()]);
        assert_eq!(
            follower.history(),
            vec![
                LogEvent::ClientVersion { version_hash: "version-dd5930ab197f4590".into() },
                LogEvent::Joining {
                    job_id: "6f1e2d3c-4b5a-4968-8777-665544332211".into(),
                    place_id: 2395,
                    ip: "203.0.113.7".into(),
                },
                LogEvent::JoinLoaded { place_id: 2395, universe_id: 4242 },
            ]
        );
        assert_eq!(follower.poll(), Vec::new());

        append_log(&older, &format!("{DISCONNECT_LINE}\n"));
        assert_eq!(follower.poll(), vec![LogEvent::Disconnected]);

        let newer = dir.join("0.751.0.7511591_20261216T060000Z_Player_BBBBB_last.log");
        let crash = dir.join("0.751.0.7511591_20261216T070000Z_Player_62372_CrashHandler_last.log");
        write_log(&crash, &[DISCONNECT_LINE], now + Duration::from_secs(7200));
        write_log(&newer, &[JOIN_LINE], now + Duration::from_secs(3600));
        assert_eq!(
            follower.poll(),
            vec![LogEvent::Joining {
                job_id: "6f1e2d3c-4b5a-4968-8777-665544332211".into(),
                place_id: 2395,
                ip: "203.0.113.7".into(),
            }]
        );
        assert_eq!(follower.poll(), Vec::new());

        append_log(&newer, &format!("{LOAD_LINE}\n"));
        assert_eq!(
            follower.poll(),
            vec![LogEvent::JoinLoaded { place_id: 2395, universe_id: 4242 }]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
