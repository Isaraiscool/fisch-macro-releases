// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! Rules about rod text and about when the hotbar is worth reading. Nothing here reads memory.
//! There is no list of rod names: the rod's name is whatever the game says it is.

use std::time::{Duration, Instant};

/// How long the hotbar must have been populated before the first rod read.
/// The hotbar fills in piece by piece after joining, and an early read gives half a name.
pub const ROD_READ_DELAY: Duration = Duration::from_millis(3000);
/// How often the rod is read again, to notice a rod swap.
pub const ROD_WATCH_INTERVAL: Duration = Duration::from_millis(3000);

/// Words in a rod's name that mean a special minigame, and the label shown for it. Checked in this order.
#[cfg(test)]
const SPECIAL_MINIGAMES: [(&str, &str); 4] =
    [("tranquility", "Tranquility"), ("lullaby", "Lullaby"), ("bellona", "Bellona"), ("waraxe", "Bellona")];

/// Cleans a hotbar label: no rich-text tags, one space per run of spaces and tabs, one line feed per run of
/// line breaks, nothing at the ends.
pub fn normalize_rod_text(text: &str) -> String {
    let unified = text.replace('\r', "\n");
    collapse_runs(&strip_tags(&unified)).trim().to_string()
}

/// Removes every `<...>` with at least one character inside. A `<` that never closes, and `<>`, stay as text.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        match after_open.find('>') {
            Some(close) if close > 0 => rest = &after_open[close + 1..],
            _ => {
                out.push('<');
                rest = after_open;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Turns each run of spaces and tabs into one space and each run of line feeds into one line feed.
fn collapse_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = None;
    for character in text.chars().map(|c| if c == '\t' { ' ' } else { c }) {
        let repeats = previous == Some(character) && matches!(character, ' ' | '\n');
        if !repeats {
            out.push(character);
        }
        previous = Some(character);
    }
    out
}

/// The rod's text on the hotbar: the cleaned text of the first slot, in slot order, that is not empty.
pub fn rod_slot_text<'a>(item_texts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    item_texts.into_iter().map(normalize_rod_text).find(|text| !text.is_empty())
}

/// Whether the slot text names the tool. The slot text carries enchant words in front of the rod name.
pub fn tool_matches_slot(tool_name: &str, slot_text: &str) -> bool {
    !tool_name.is_empty() && slot_text.to_ascii_lowercase().contains(&tool_name.to_ascii_lowercase())
}

/// Hotbar items that are never a rod, used only while the list of owned rods cannot be read.
const NOT_RODS: [&str; 5] = ["equipment bag", "bait crate", "compass", "bag", "tool"];

/// The rod a hotbar read stands for. With the owned rods known it is the one of them that the read names exactly,
/// or that the read ends with (a slot text carries enchant words in front). Without the list, anything that is
/// not an obvious hotbar item.
/// True for the Requiem rod: its passive gives progress for every press and let-go with the fish on the bar.
pub fn is_requiem(name: &str) -> bool {
    name.to_ascii_lowercase().contains("requiem")
}

pub fn owned_rod(read: &str, owned: Option<&[String]>) -> Option<String> {
    let read = read.trim();
    let lower = read.to_lowercase();
    let Some(owned) = owned else {
        let obvious = NOT_RODS.contains(&lower.as_str()) || lower.contains("equipment bag");
        return (!read.is_empty() && !obvious).then(|| read.to_string());
    };
    if let Some(rod) = owned.iter().find(|rod| rod.to_lowercase() == lower) {
        return Some(rod.clone());
    }
    let ends_with_rod = |rod: &&String| {
        let name = rod.to_lowercase();
        lower.strip_suffix(name.as_str()).is_some_and(|front| front.ends_with(|c: char| c.is_whitespace()))
    };
    owned.iter().filter(ends_with_rod).max_by_key(|rod| rod.len()).cloned()
}

/// The label of the special minigame of a rod the normal loop was not built for.
#[cfg(test)]
pub fn special_minigame(rod: &str) -> Option<&'static str> {
    let name = rod.to_lowercase();
    SPECIAL_MINIGAMES.iter().find(|(word, _)| name.contains(word)).map(|&(_, label)| label)
}

/// Decides when the hotbar is worth reading and remembers the last rod name.
pub struct RodTracker {
    read_delay: Duration,
    watch_interval: Duration,
    rod: Option<String>,
    /// Since when the hotbar has been populated without a break.
    populated_since: Option<Instant>,
    last_read: Option<Instant>,
}

impl RodTracker {
    pub fn new(read_delay: Duration, watch_interval: Duration) -> Self {
        Self { read_delay, watch_interval, rod: None, populated_since: None, last_read: None }
    }

    /// Whether to read the hotbar now. Answering yes counts as a read.
    pub fn should_read(&mut self, now: Instant, hotbar_populated: bool) -> bool {
        if self.rod.is_none() && !self.hotbar_settled(now, hotbar_populated) {
            return false;
        }
        if self.last_read.is_some_and(|read| now.saturating_duration_since(read) < self.watch_interval) {
            return false;
        }
        self.last_read = Some(now);
        true
    }

    /// Whether the hotbar has been populated without a break for the read delay.
    fn hotbar_settled(&mut self, now: Instant, hotbar_populated: bool) -> bool {
        if !hotbar_populated {
            self.populated_since = None;
            return false;
        }
        let since = *self.populated_since.get_or_insert(now);
        now.saturating_duration_since(since) >= self.read_delay
    }

    /// Takes the result of a read. Returns the name only when it is a new rod.
    pub fn commit(&mut self, read: Option<String>) -> Option<String> {
        let name = read.filter(|name| !name.trim().is_empty())?;
        if self.rod.as_deref() == Some(name.as_str()) {
            return None;
        }
        self.rod = Some(name.clone());
        Some(name)
    }

    /// Forgets the rod and both clocks.
    pub fn reset(&mut self) {
        self.rod = None;
        self.populated_since = None;
        self.last_read = None;
    }

    pub fn current(&self) -> Option<&str> {
        self.rod.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker() -> RodTracker {
        RodTracker::new(ROD_READ_DELAY, ROD_WATCH_INTERVAL)
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_label_is_cleaned_of_tags_and_extra_whitespace() {
        let label = "  <font color=\"#fff\">Propensity</font>\t\tSpirit\r\n\r\nNoiseform  ";
        assert_eq!(normalize_rod_text(label), "Propensity Spirit\nNoiseform");
    }

    #[test]
    fn angle_brackets_that_are_not_tags_stay() {
        assert_eq!(normalize_rod_text("1 < 2"), "1 < 2");
        assert_eq!(normalize_rod_text("<>x"), "<>x");
    }

    #[test]
    fn whitespace_alone_cleans_to_nothing() {
        assert_eq!(normalize_rod_text(" \t\r\n "), "");
    }

    #[test]
    fn the_rod_is_the_first_slot_with_text() {
        let slots = ["", "  ", "Propensity Spirit Noiseform", "Bait"];
        assert_eq!(rod_slot_text(slots), Some("Propensity Spirit Noiseform".to_string()));
    }

    #[test]
    fn blank_slots_or_no_slots_give_no_rod() {
        assert_eq!(rod_slot_text(["", " \t", "<b></b>"]), None);
        assert_eq!(rod_slot_text([]), None);
    }

    #[test]
    fn a_rod_needs_no_known_name() {
        assert_eq!(rod_slot_text(["Some Brand New Stick"]), Some("Some Brand New Stick".to_string()));
    }

    #[test]
    fn a_tool_matches_the_slot_that_ends_with_its_name() {
        assert!(tool_matches_slot("Noiseform", "Propensity Spirit Noiseform"));
        assert!(tool_matches_slot("noiseFORM", "Propensity Spirit Noiseform"));
        assert!(!tool_matches_slot("", "Propensity Spirit Noiseform"));
        assert!(!tool_matches_slot("Noiseform", "Bait Crate"));
    }

    #[test]
    fn special_rods_are_named_by_their_minigame() {
        assert_eq!(special_minigame("Rod Of Tranquility"), Some("Tranquility"));
        assert_eq!(special_minigame("Hasty Lullaby Rod"), Some("Lullaby"));
        assert_eq!(special_minigame("Bellona's Fury"), Some("Bellona"));
        assert_eq!(special_minigame("WARAXE"), Some("Bellona"));
        assert_eq!(special_minigame("Propensity Spirit Noiseform"), None);
    }

    #[test]
    fn only_an_owned_rod_is_accepted() {
        let owned: Vec<String> = ["Noiseform", "Flimsy Rod"].map(String::from).to_vec();
        assert_eq!(owned_rod("Noiseform", Some(&owned)), Some("Noiseform".to_string()));
        assert_eq!(owned_rod("Propensity Spirit Noiseform", Some(&owned)), Some("Noiseform".to_string()));
        assert_eq!(owned_rod("Equipment Bag", Some(&owned)), None);
        assert_eq!(owned_rod("Equipment Bag", None), None);
        assert_eq!(owned_rod("Bait Crate", None), None);
        assert_eq!(owned_rod("Some Brand New Stick", None), Some("Some Brand New Stick".to_string()));
    }

    #[test]
    fn the_first_read_waits_for_a_settled_hotbar() {
        let (mut tracker, start) = (tracker(), Instant::now());
        assert!(!tracker.should_read(start, false));
        assert!(!tracker.should_read(start + ms(1000), true));
        assert!(!tracker.should_read(start + ms(3999), true));
        assert!(tracker.should_read(start + ms(4000), true));
        assert_eq!(tracker.commit(None), None);
        assert!(!tracker.should_read(start + ms(6999), true));
        assert!(tracker.should_read(start + ms(7000), true));
    }

    #[test]
    fn a_break_in_the_hotbar_starts_the_wait_over() {
        let (mut tracker, start) = (tracker(), Instant::now());
        assert!(!tracker.should_read(start, true));
        assert!(!tracker.should_read(start + ms(2000), false));
        assert!(!tracker.should_read(start + ms(2500), true));
        assert!(!tracker.should_read(start + ms(5499), true));
        assert!(tracker.should_read(start + ms(5500), true));
    }

    #[test]
    fn only_a_new_name_is_reported() {
        let (mut tracker, start) = (tracker(), Instant::now());
        assert_eq!(tracker.commit(Some("Noiseform".into())), Some("Noiseform".to_string()));
        assert_eq!(tracker.commit(Some("Noiseform".into())), None);
        assert_eq!(tracker.commit(Some("  ".into())), None);
        assert_eq!(tracker.commit(None), None);
        assert_eq!(tracker.current(), Some("Noiseform"));
        assert_eq!(tracker.commit(Some("Flimsy Rod".into())), Some("Flimsy Rod".to_string()));
        assert_eq!(tracker.current(), Some("Flimsy Rod"));
        assert!(tracker.should_read(start, false));
    }

    #[test]
    fn a_known_rod_is_read_again_every_interval() {
        let (mut tracker, start) = (tracker(), Instant::now());
        assert!(!tracker.should_read(start, true));
        assert!(tracker.should_read(start + ms(3000), true));
        tracker.commit(Some("Noiseform".into()));
        assert!(!tracker.should_read(start + ms(3500), false));
        assert!(tracker.should_read(start + ms(6000), false));
    }

    #[test]
    fn reset_forgets_the_rod_and_the_clocks() {
        let (mut tracker, start) = (tracker(), Instant::now());
        tracker.should_read(start, true);
        tracker.commit(Some("Noiseform".into()));
        tracker.reset();
        assert_eq!(tracker.current(), None);
        let later = start + ms(60_000);
        assert!(!tracker.should_read(later, true));
        assert!(tracker.should_read(later + ms(3000), true));
    }

    #[test]
    fn the_requiem_rod_is_known_by_name() {
        assert!(is_requiem("Requiem"));
        assert!(is_requiem("Requiem Rod"));
        assert!(!is_requiem("Noiseform"));
    }
}
