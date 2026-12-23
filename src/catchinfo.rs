// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Fish info for a catch row: the game's "You just caught" announcement and the reel's special traits.

use std::time::{Duration, Instant};

use crate::catchlog::FishInfo;

/// Only announcements that start with this are the player's own catch. "Extra!" and "Duplicate!" lines are not.
const CATCH_PREFIX: &str = "You just caught";
const ARTICLES: [&str; 2] = [" an ", " a "];
const WEIGHT_UNIT: &str = "kg";
/// An announcement that has not been shown for this long is forgotten.
const FORGET_AFTER: Duration = Duration::from_secs(1);

/// What a catch announcement says about the fish.
#[derive(Debug, Clone, PartialEq)]
pub struct CatchMessage {
    pub name: String,
    pub weight_kg: Option<f32>,
    /// The text inside the trailing brackets, as the game shows it: "0.77%" or "1/174,878".
    pub chance: Option<String>,
}

/// True for the text of the player's own catch announcement.
pub fn is_catch_message(text: &str) -> bool {
    text.trim_start().starts_with(CATCH_PREFIX)
}

/// Reads "You just caught a <name> at <n>kg! (<chance>)". None for any other text.
pub fn parse_catch_message(text: &str) -> Option<CatchMessage> {
    let rest = text.trim().strip_prefix(CATCH_PREFIX)?;
    let rest = ARTICLES.iter().find_map(|article| rest.strip_prefix(article))?;
    let (name, tail) = rest.rsplit_once(" at ")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some(CatchMessage { name: name.to_string(), weight_kg: weight_kg(tail), chance: chance(tail) })
}

/// The number before "kg". Thousands separators are dropped.
fn weight_kg(tail: &str) -> Option<f32> {
    let (number, _) = tail.split_once(WEIGHT_UNIT)?;
    let weight: f32 = number.trim().replace(',', "").parse().ok()?;
    (weight.is_finite() && weight >= 0.0).then_some(weight)
}

/// The text inside the brackets that end the message.
fn chance(tail: &str) -> Option<String> {
    let inside = tail.trim_end().strip_suffix(')')?;
    let (_, inside) = inside.rsplit_once('(')?;
    let inside = inside.trim();
    (!inside.is_empty()).then(|| inside.to_string())
}

impl CatchMessage {
    /// Writes the name, weight and chance into a catch row. A message with no chance leaves the chance blank.
    pub fn fill(self, fish: &mut FishInfo) {
        fish.name = Some(self.name);
        fish.weight = self.weight_kg.map(|weight| format!("{weight}{WEIGHT_UNIT}"));
        fish.chance = Some(self.chance.unwrap_or_default());
    }
}

/// One catch announcement on screen: the address of its frame and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub id: usize,
    pub text: String,
}

struct Sighting {
    shown: Announcement,
    first_seen: Instant,
    last_seen: Instant,
    /// A catch row already took this message.
    claimed: bool,
}

/// Remembers which catch announcements were seen and when, and the special traits of the current reel.
/// Announcements stay on screen across reels, so a catch row only takes one first seen after its reel started.
#[derive(Default)]
pub struct FishWatch {
    sightings: Vec<Sighting>,
    traits: Vec<String>,
}

impl FishWatch {
    /// Takes the announcements on screen at `now`.
    pub fn observe(&mut self, shown: Vec<Announcement>, now: Instant) {
        for announcement in shown {
            match self.sightings.iter_mut().find(|sighting| sighting.shown == announcement) {
                Some(sighting) => sighting.last_seen = now,
                None => self.sightings.push(Sighting { shown: announcement, first_seen: now, last_seen: now, claimed: false }),
            }
        }
        self.sightings.retain(|sighting| now.saturating_duration_since(sighting.last_seen) < FORGET_AFTER);
    }

    /// The oldest unclaimed catch message first seen after `since`. It is not given out again.
    pub fn claim(&mut self, since: Instant) -> Option<CatchMessage> {
        for sighting in self.sightings.iter_mut().filter(|sighting| !sighting.claimed && sighting.first_seen > since) {
            sighting.claimed = true;
            if let Some(message) = parse_catch_message(&sighting.shown.text) {
                return Some(message);
            }
        }
        None
    }

    /// A new reel: the traits of the last one are dropped.
    pub fn reel_started(&mut self) {
        self.traits.clear();
    }

    /// Adds the traits read from the reel just now. A trait seen once stays for the whole reel.
    pub fn add_traits(&mut self, names: Vec<String>) {
        for name in names {
            if !self.traits.contains(&name) {
                self.traits.push(name);
            }
        }
    }

    /// The reel's traits joined with spaces. Empty when it had none.
    pub fn traits_text(&self) -> String {
        self.traits.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> CatchMessage {
        parse_catch_message(text).expect("a catch message")
    }

    fn shown(id: usize, text: &str) -> Announcement {
        Announcement { id, text: text.to_string() }
    }

    #[test]
    fn a_plain_catch_has_a_name_and_weight_and_no_chance() {
        let message = parsed("You just caught a Sockeye Salmon at 7.4kg!");
        assert_eq!(message, CatchMessage { name: "Sockeye Salmon".into(), weight_kg: Some(7.4), chance: None });
    }

    #[test]
    fn the_chance_is_kept_exactly_as_shown() {
        let percent = parsed("You just caught a Big Soultorn Molasses Cookie at 2.3kg! (0.77%)");
        assert_eq!(percent.name, "Big Soultorn Molasses Cookie");
        assert_eq!(percent.weight_kg, Some(2.3));
        assert_eq!(percent.chance.as_deref(), Some("0.77%"));
        let odds = parsed("You just caught a Sparkling Big Albino Peppermint Mocha at 2.3kg! (1/174,878)");
        assert_eq!(odds.name, "Sparkling Big Albino Peppermint Mocha");
        assert_eq!(odds.chance.as_deref(), Some("1/174,878"));
    }

    #[test]
    fn an_is_an_article_too() {
        let message = parsed("You just caught an Albino Eel at 0.5kg! (12%)");
        assert_eq!(message.name, "Albino Eel");
        assert_eq!(message.weight_kg, Some(0.5));
    }

    #[test]
    fn thousands_separators_in_the_weight_are_dropped() {
        assert_eq!(parsed("You just caught a Megalodon at 12,345.6kg! (1/2,000)").weight_kg, Some(12_345.6));
        assert_eq!(parsed("You just caught a Whale at 1,000kg!").weight_kg, Some(1_000.0));
    }

    #[test]
    fn a_name_with_at_in_it_is_kept_whole() {
        let message = parsed("You just caught a Cat at Sea at 3kg!");
        assert_eq!(message.name, "Cat at Sea");
        assert_eq!(message.weight_kg, Some(3.0));
    }

    #[test]
    fn an_unreadable_weight_leaves_the_name() {
        let message = parsed("You just caught a Trout at heavy!");
        assert_eq!(message, CatchMessage { name: "Trout".into(), weight_kg: None, chance: None });
        assert_eq!(parsed("You just caught a Trout at -2kg!").weight_kg, None);
    }

    #[test]
    fn surrounding_spaces_are_ignored() {
        assert_eq!(parsed("  You just caught a Trout at 1.5kg! (3%)  ").chance.as_deref(), Some("3%"));
    }

    #[test]
    fn other_text_is_not_a_catch_message() {
        for text in [
            "",
            "Equipped Rod Name Here!",
            "Bestiary: New Max Weight!",
            "Extra! You just caught a Big Soultorn Fireplace Pacu at 5.2kg! (1.56%)",
            "Duplicate! You just caught a Big Flowed Christmas Tree Trout at 3.4kg!",
            "You just caught",
            "You just caught a Trout",
            "You just caught Trout at 2kg!",
            "You just caught a  at 2kg!",
            "You just caughta Trout at 2kg!",
        ] {
            assert_eq!(parse_catch_message(text), None, "{text:?}");
        }
        assert!(is_catch_message("You just caught a Trout at 2kg!"));
        assert!(!is_catch_message("Extra! You just caught a Trout at 2kg!"));
    }

    #[test]
    fn a_message_fills_the_fish_fields() {
        let mut fish = FishInfo { mutation: Some("Shiny".into()), ..FishInfo::default() };
        parsed("You just caught a Trout at 1,234.5kg! (0.77%)").fill(&mut fish);
        assert_eq!(fish.name.as_deref(), Some("Trout"));
        assert_eq!(fish.weight.as_deref(), Some("1234.5kg"));
        assert_eq!(fish.chance.as_deref(), Some("0.77%"));
        assert_eq!(fish.mutation.as_deref(), Some("Shiny"));

        parsed("You just caught a Trout at 2kg!").fill(&mut fish);
        assert_eq!(fish.weight.as_deref(), Some("2kg"));
        assert_eq!(fish.chance.as_deref(), Some(""), "the game showed no chance");
    }

    #[test]
    fn only_a_message_first_seen_after_the_reel_started_is_claimed() {
        let t0 = Instant::now();
        let reel_started = t0 + Duration::from_secs(5);
        let mut watch = FishWatch::default();
        let old = shown(1, "You just caught a Ginger Snapper at 2.3kg! (9.61%)");
        watch.observe(vec![old.clone()], t0);
        watch.observe(vec![old.clone()], reel_started + Duration::from_secs(4));
        assert_eq!(watch.claim(reel_started), None, "the last catch's message is still on screen");

        let new = shown(2, "You just caught a Big Cinnamon Cod at 2.5kg! (3.61%)");
        watch.observe(vec![old, new], reel_started + Duration::from_secs(9));
        assert_eq!(watch.claim(reel_started).map(|message| message.name).as_deref(), Some("Big Cinnamon Cod"));
        assert_eq!(watch.claim(reel_started), None, "a message is given out once");
    }

    #[test]
    fn the_same_text_in_a_new_frame_is_a_new_message() {
        let t0 = Instant::now();
        let mut watch = FishWatch::default();
        let text = "You just caught a Trout at 2kg!";
        watch.observe(vec![shown(1, text)], t0);
        watch.observe(vec![shown(1, text), shown(2, text)], t0 + Duration::from_secs(8));
        assert!(watch.claim(t0 + Duration::from_secs(3)).is_some());
        assert_eq!(watch.claim(t0 + Duration::from_secs(3)), None);
    }

    #[test]
    fn one_missed_read_does_not_make_an_old_message_new() {
        let t0 = Instant::now();
        let mut watch = FishWatch::default();
        let old = shown(1, "You just caught a Trout at 2kg!");
        watch.observe(vec![old.clone()], t0);
        watch.observe(Vec::new(), t0 + Duration::from_millis(100));
        watch.observe(vec![old.clone()], t0 + Duration::from_millis(200));
        assert_eq!(watch.claim(t0 + Duration::from_millis(50)), None);

        watch.observe(Vec::new(), t0 + Duration::from_millis(200) + FORGET_AFTER);
        watch.observe(vec![old], t0 + Duration::from_secs(5));
        assert!(watch.claim(t0 + Duration::from_secs(4)).is_some(), "a frame gone for a second was a different one");
    }

    #[test]
    fn a_message_that_does_not_parse_is_skipped() {
        let t0 = Instant::now();
        let mut watch = FishWatch::default();
        let later = t0 + Duration::from_secs(1);
        watch.observe(vec![shown(1, "You just caught"), shown(2, "You just caught a Trout at 2kg!")], later);
        assert_eq!(watch.claim(t0).map(|message| message.name).as_deref(), Some("Trout"));
    }

    #[test]
    fn traits_are_kept_once_each_for_the_whole_reel() {
        let mut watch = FishWatch::default();
        assert_eq!(watch.traits_text(), "");
        watch.add_traits(vec!["Shiny".into()]);
        watch.add_traits(Vec::new());
        watch.add_traits(vec!["Shiny".into(), "Sparkling".into()]);
        assert_eq!(watch.traits_text(), "Shiny Sparkling");
        watch.reel_started();
        assert_eq!(watch.traits_text(), "");
    }
}
