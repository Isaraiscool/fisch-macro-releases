// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Bug codes: a short code for every problem the window shows, so a player can send just the code, and the
//! bug report the Log tab copies. docs/BUG_CODES.md lists the same codes for whoever answers the report.

use crate::offsets::{OffsetsStatus, offsets_line};
use crate::worker::{self, AttachStatus, Snapshot};

/// One bug code and what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BugCode {
    pub code: &'static str,
    pub meaning: &'static str,
}

const fn bug(code: &'static str, meaning: &'static str) -> BugCode {
    BugCode { code, meaning }
}

pub const OFFSETS_NOT_OUT: BugCode = bug("E201", "no offsets site has this Roblox build yet");
pub const OFFSETS_OFFLINE: BugCode = bug("E202", "the offsets sites could not be reached");
pub const OFFSETS_DONT_FIT: BugCode = bug("E203", "the offsets do not fit this Roblox build");
pub const CAST_TIMEOUT: BugCode = bug("E301", "the cast timed out");
pub const DISCONNECTED: BugCode = bug("E302", "Roblox disconnected");
pub const NOT_IN_FISCH: BugCode = bug("E303", "the game is not Fisch");
pub const READ_GONE: BugCode = bug("E304", "a game object the macro reads went away");
pub const READ_FAILED: BugCode = bug("E305", "a memory read failed");
pub const READ_BAD: BugCode = bug("E306", "a memory read gave a bad value");
pub const NO_HARPOON: BugCode = bug("E311", "no harpoon gun found");
pub const HARPOON_STUCK: BugCode = bug("E312", "the harpoon minigame would not close");
pub const OTHER_STOP: BugCode = bug("E399", "the macro stopped by itself");
pub const TOTEM_FAILED: BugCode = bug("E401", "a totem could not be used");
pub const RECHARGE_FAILED: BugCode = bug("E402", "the rod's Power could not be refilled");
pub const ROD_SWAP_FAILED: BugCode = bug("E403", "Rod swap failed");
pub const APPRAISE_FAILED: BugCode = bug("E404", "Appraise failed");
pub const AQUARIUM_SKIPPED: BugCode = bug("E501", "the aquarium was skipped");
pub const AQUARIUM_OFF: BugCode = bug("E502", "the aquarium was turned off until the next Start");
pub const AQUARIUM_STOPPED: BugCode = bug("E503", "the aquarium run broke off");
pub const ENCHANT_FAILED: BugCode = bug("E601", "enchanting stopped on a problem");
pub const SETTINGS_NOT_SAVED: BugCode = bug("E801", "the settings could not be saved");
pub const HOTKEY_FAILED: BugCode = bug("E802", "a hotkey could not be set");
pub const INTERNAL: BugCode = bug("E901", "internal error in the macro");

/// Every code, in order, for the test that checks docs/BUG_CODES.md lists them all.
#[cfg(test)]
pub const ALL: [BugCode; 23] = [
    OFFSETS_NOT_OUT,
    OFFSETS_OFFLINE,
    OFFSETS_DONT_FIT,
    CAST_TIMEOUT,
    DISCONNECTED,
    NOT_IN_FISCH,
    READ_GONE,
    READ_FAILED,
    READ_BAD,
    NO_HARPOON,
    HARPOON_STUCK,
    OTHER_STOP,
    TOTEM_FAILED,
    RECHARGE_FAILED,
    ROD_SWAP_FAILED,
    APPRAISE_FAILED,
    AQUARIUM_SKIPPED,
    AQUARIUM_OFF,
    AQUARIUM_STOPPED,
    ENCHANT_FAILED,
    SETTINGS_NOT_SAVED,
    HOTKEY_FAILED,
    INTERNAL,
];

/// The code of an offsets state that keeps the macro from attaching.
pub fn of_offsets(status: &OffsetsStatus) -> Option<BugCode> {
    match status {
        OffsetsStatus::WaitingForBuild { .. } => Some(OFFSETS_NOT_OUT),
        OffsetsStatus::Offline { .. } => Some(OFFSETS_OFFLINE),
        OffsetsStatus::DontFit { .. } => Some(OFFSETS_DONT_FIT),
        _ => None,
    }
}

/// The code of a stop reason, or None for a stop by the player.
pub fn of_stop(reason: &str) -> Option<BugCode> {
    let reason = reason.to_lowercase();
    let has = |part: &str| reason.contains(part);
    if has("stopped by you") {
        None
    } else if has("internal error") {
        Some(INTERNAL)
    } else if has("cast timed out") {
        Some(CAST_TIMEOUT)
    } else if has("disconnected") {
        Some(DISCONNECTED)
    } else if has("not in fisch") {
        Some(NOT_IN_FISCH)
    } else if has(" is gone") {
        Some(READ_GONE)
    } else if has("could not read") {
        Some(READ_FAILED)
    } else if has("bad value") {
        Some(READ_BAD)
    } else if has("no harpoon gun") {
        Some(NO_HARPOON)
    } else if has("minigame will not close") {
        Some(HARPOON_STUCK)
    } else {
        Some(OTHER_STOP)
    }
}

/// The code of a note or notice under the status line, or None for a note that is not a problem.
pub fn of_note(note: &str) -> Option<BugCode> {
    let starts = |prefix: &str| note.starts_with(prefix);
    if starts("Internal error") {
        Some(INTERNAL)
    } else if starts("Totem: ") {
        Some(TOTEM_FAILED)
    } else if starts("Recharge: ") {
        Some(RECHARGE_FAILED)
    } else if starts("Rod swap: ") {
        Some(ROD_SWAP_FAILED)
    } else if starts("Appraise failed: ") {
        Some(APPRAISE_FAILED)
    } else if starts("Aquarium skipped: ") {
        Some(AQUARIUM_SKIPPED)
    } else if starts("Aquarium off until the next Start: ") {
        Some(AQUARIUM_OFF)
    } else if starts("Aquarium: ") {
        Some(AQUARIUM_STOPPED)
    } else if starts("Enchanting stopped after ") {
        Some(ENCHANT_FAILED)
    } else if starts("Settings were not saved") {
        Some(SETTINGS_NOT_SAVED)
    } else if starts("Hotkey not") {
        Some(HOTKEY_FAILED)
    } else {
        None
    }
}

/// The code of the status line: offsets that don't fit, or a stop the player did not ask for.
pub fn of_status(snapshot: &Snapshot) -> Option<BugCode> {
    match snapshot.attach {
        AttachStatus::OffsetsDontFit => Some(OFFSETS_DONT_FIT),
        AttachStatus::Attached if !snapshot.is_running() && snapshot.chore.is_none() => {
            snapshot.status.stop_reason.as_deref().and_then(of_stop)
        }
        _ => None,
    }
}

/// Every code the window shows now, without repeats: status line, offsets line, then the notes.
pub fn shown(snapshot: &Snapshot, notice: Option<&str>) -> Vec<BugCode> {
    let notes = [snapshot.note.as_deref(), notice].into_iter().flatten().filter_map(of_note);
    let mut codes = Vec::new();
    for code in of_status(snapshot).into_iter().chain(of_offsets(&snapshot.offsets)).chain(notes) {
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes
}

/// A shown text with its code after it: "Cast timed out · E301".
pub fn tagged(text: &str, code: Option<BugCode>) -> String {
    match code {
        Some(code) => format!("{text} \u{b7} {}", code.code),
        None => text.to_string(),
    }
}

/// What the bug report holds besides the window's state.
pub struct ReportParts<'a> {
    pub version: &'a str,
    pub time: &'a str,
    pub mode: &'a str,
    /// The codes seen this session with the time each first showed, oldest first.
    pub seen: &'a [(String, BugCode)],
    /// The newest log lines, oldest first, already as "time level message".
    pub log: &'a [String],
    /// Lines naming the deep-log files to send along, each already "label: path". Empty when deep logs are off.
    pub files: &'a [String],
}

/// The text the Copy bug report button puts on the clipboard. It holds no machine id or
/// webhook address.
pub fn report(snapshot: &Snapshot, notice: Option<&str>, parts: &ReportParts) -> String {
    let now: Vec<String> = shown(snapshot, notice).iter().map(|code| format!("{} ({})", code.code, code.meaning)).collect();
    let seen: Vec<String> = parts.seen.iter().map(|(time, code)| format!("{} at {time}", code.code)).collect();
    let none = || "none".to_string();
    let mut text = String::new();
    text.push_str("Fisch Macro bug report\n");
    text.push_str(&format!("Version: {}\n", parts.version));
    text.push_str(&format!("Time: {}\n", parts.time));
    text.push_str(&format!("Mode: {}\n", parts.mode));
    text.push_str(&format!("Status: {}\n", worker::status_line(snapshot)));
    text.push_str(&format!("Offsets: {}\n", offsets_line(&snapshot.offsets)));
    for note in [snapshot.note.as_deref(), notice].into_iter().flatten() {
        text.push_str(&format!("Note: {note}\n"));
    }
    text.push_str(&format!("Codes now: {}\n", if now.is_empty() { none() } else { now.join(", ") }));
    text.push_str(&format!("Codes this session: {}\n", if seen.is_empty() { none() } else { seen.join(", ") }));
    for file in parts.files {
        text.push_str(file);
        text.push('\n');
    }
    text.push_str(&format!("Last {} log lines:\n", parts.log.len()));
    for line in parts.log {
        text.push_str(line);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ReadFault, StopReason};

    #[test]
    fn every_code_is_unique_and_listed_in_the_docs() {
        let docs = include_str!("../docs/BUG_CODES.md");
        for (index, code) in ALL.iter().enumerate() {
            assert!(ALL[index + 1..].iter().all(|other| other.code != code.code), "{} twice", code.code);
            assert!(docs.contains(code.code), "{} is not in docs/BUG_CODES.md", code.code);
        }
    }

    #[test]
    fn the_stop_reasons_the_macro_gives_have_their_codes() {
        let cases = [
            (StopReason::User.to_string(), None),
            (StopReason::CastTimeout.to_string(), Some(CAST_TIMEOUT)),
            (StopReason::Disconnected.to_string(), Some(DISCONNECTED)),
            (StopReason::Fault("internal error".into()).to_string(), Some(INTERNAL)),
            (StopReason::Fault(ReadFault::NotInFisch.to_string()).to_string(), Some(NOT_IN_FISCH)),
            (StopReason::Fault(ReadFault::Gone("the reel GUI").to_string()).to_string(), Some(READ_GONE)),
            (StopReason::Fault(ReadFault::Unreadable("the bar").to_string()).to_string(), Some(READ_FAILED)),
            (StopReason::Fault(ReadFault::BadValue("the bar").to_string()).to_string(), Some(READ_BAD)),
            ("No harpoon gun found".to_string(), Some(NO_HARPOON)),
            ("The minigame will not close".to_string(), Some(HARPOON_STUCK)),
            ("Something new".to_string(), Some(OTHER_STOP)),
        ];
        for (reason, code) in cases {
            assert_eq!(of_stop(&reason), code, "{reason}");
        }
    }

    #[test]
    fn problem_notes_have_codes_and_plain_notes_do_not() {
        assert_eq!(of_note("Totem: no totem in the hotbar"), Some(TOTEM_FAILED));
        assert_eq!(of_note("Recharge: no plain Enchant Relic shows in the inventory"), Some(RECHARGE_FAILED));
        assert_eq!(of_note("Rod swap: the Equipment Bag is not in the hotbar"), Some(ROD_SWAP_FAILED));
        assert_eq!(of_note("Appraise failed: the Appraiser said \"x\" (0 tries, 0 C$)"), Some(APPRAISE_FAILED));
        assert_eq!(of_note("Appraisal done: Albino after 2 tries, 278 C$ (Albino Trout)"), None);
        assert_eq!(of_note("Aquarium skipped: the window did not open"), Some(AQUARIUM_SKIPPED));
        assert_eq!(of_note("Aquarium off until the next Start: x"), Some(AQUARIUM_OFF));
        assert_eq!(of_note("Aquarium: took too long"), Some(AQUARIUM_STOPPED));
        assert_eq!(of_note("Enchanting stopped after 3 rolls: x"), Some(ENCHANT_FAILED));
        assert_eq!(of_note("Internal error: the macro was stopped, see the log"), Some(INTERNAL));
        assert_eq!(of_note("Hotkey not set: F1 is taken"), Some(HOTKEY_FAILED));
        assert_eq!(of_note("Hotkey not changed: F1 is taken"), Some(HOTKEY_FAILED));
        assert_eq!(of_note("Settings were not saved: disk full"), Some(SETTINGS_NOT_SAVED));
        assert_eq!(of_note("Got it in 4 rolls: Rod"), None);
        assert_eq!(of_note("The mode applies from the next start"), None);
    }

    #[test]
    fn offsets_that_block_the_macro_have_codes() {
        let build = "version-1111aaaa2222bbbb".to_string();
        assert_eq!(of_offsets(&OffsetsStatus::WaitingForBuild { build: build.clone() }), Some(OFFSETS_NOT_OUT));
        assert_eq!(of_offsets(&OffsetsStatus::Offline { build: build.clone() }), Some(OFFSETS_OFFLINE));
        assert_eq!(of_offsets(&OffsetsStatus::DontFit { build: build.clone() }), Some(OFFSETS_DONT_FIT));
        assert_eq!(of_offsets(&OffsetsStatus::Fetching { build }), None);
    }

    #[test]
    fn the_window_lists_each_code_once_and_tags_its_text() {
        let mut snapshot = Snapshot { attach: AttachStatus::Attached, ..Snapshot::default() };
        snapshot.status.stop_reason = Some(StopReason::CastTimeout.to_string());
        snapshot.note = Some("Hotkey not set: F1".into());
        let codes = shown(&snapshot, Some("Hotkey not changed: F2"));
        assert_eq!(codes, [CAST_TIMEOUT, HOTKEY_FAILED]);
        assert_eq!(tagged("Cast timed out", Some(CAST_TIMEOUT)), "Cast timed out \u{b7} E301");
        assert_eq!(tagged("Ready", None), "Ready");
    }

    #[test]
    fn the_report_has_the_state_codes_and_log() {
        let mut snapshot = Snapshot { attach: AttachStatus::Attached, ..Snapshot::default() };
        snapshot.status.stop_reason = Some(StopReason::Disconnected.to_string());
        let seen = [("12:00:01".to_string(), DISCONNECTED)];
        let log = ["12:00:01 WARN Roblox disconnected".to_string()];
        let files = ["Newest reel trace: C:\\reels\\reel-1.csv".to_string()];
        let parts = ReportParts { version: "0.3.8", time: "2026-12-18 12:00:02", mode: "Rod", seen: &seen, log: &log, files: &files };
        let text = report(&snapshot, None, &parts);
        assert!(text.contains("Newest reel trace: C:\\reels\\reel-1.csv\n"));
        assert!(text.contains("Version: 0.3.8"));
        assert!(text.contains("Codes now: E302 (Roblox disconnected)"));
        assert!(text.contains("Codes this session: E302 at 12:00:01"));
        assert!(text.ends_with("12:00:01 WARN Roblox disconnected\n"));
    }
}
