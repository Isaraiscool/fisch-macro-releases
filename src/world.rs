// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The server's world state: weather, time, season, the server event, and the hunts and migrations
//! that are running. Read from `ReplicatedStorage.world` and `Workspace.zones.fishing`, see docs/HUNTS.md.
//! The server's location values are never read.

use std::collections::BTreeSet;

use crate::instance::{Game, UNREADABLE_NAME};
use crate::offsets::Offsets;
use crate::process::Process;

/// What the game writes into a value that has nothing in it.
pub const NOTHING: &str = "None";
/// A longer value is taken for a garbage read.
const VALUE_MAX: usize = 64;
/// A hunt is called ended once this many reads in a row did not show its zone.
const MISSES_TO_END: u32 = 2;
const SEPARATOR: &str = " \u{b7} ";
/// The four layers of the weather, as the children of `weather` are named.
const LAYER_NAMES: [&str; 4] = ["squall", "astral", "sovereign", "meteorological"];

/// One part of the world state that a change is reported for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Weather,
    Squall,
    Astral,
    Sovereign,
    Meteorological,
    Cycle,
    Season,
    Event,
    AdminEvent,
    Blizzard,
    Meteor,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Weather => "Weather",
            Field::Squall => "Squall weather",
            Field::Astral => "Astral weather",
            Field::Sovereign => "Sovereign weather",
            Field::Meteorological => "Meteorological weather",
            Field::Cycle => "Time",
            Field::Season => "Season",
            Field::Event => "Server event",
            Field::AdminEvent => "Admin event",
            Field::Blizzard => "Blizzard",
            Field::Meteor => "Meteor",
        }
    }

    /// The server event and the admin event: the two a ping for events is about.
    pub fn is_server_event(self) -> bool {
        matches!(self, Field::Event | Field::AdminEvent)
    }
}

/// One read of the world. An empty text, a `None` flag and `None` spawns were not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorldState {
    pub weather: String,
    /// Squall, astral, sovereign and meteorological, in that order.
    pub layers: [String; 4],
    pub cycle: String,
    pub season: String,
    pub event: String,
    pub admin_event: String,
    pub blizzard: Option<bool>,
    pub meteor: Option<bool>,
    /// The names of the hunt and migration zones, sorted.
    pub spawns: Option<Vec<String>>,
}

fn flag_text(flag: Option<bool>) -> String {
    flag.map_or_else(String::new, |on| if on { "on" } else { "off" }.to_string())
}

/// True for a value that is read and says something: not empty and not the game's "None".
fn is_something(text: &str) -> bool {
    !text.is_empty() && text != NOTHING
}

impl WorldState {
    /// Every reported part with its text. An unread part has an empty text.
    fn parts(&self) -> [(Field, String); 11] {
        let [squall, astral, sovereign, meteorological] = self.layers.clone();
        [
            (Field::Weather, self.weather.clone()),
            (Field::Squall, squall),
            (Field::Astral, astral),
            (Field::Sovereign, sovereign),
            (Field::Meteorological, meteorological),
            (Field::Cycle, self.cycle.clone()),
            (Field::Season, self.season.clone()),
            (Field::Event, self.event.clone()),
            (Field::AdminEvent, self.admin_event.clone()),
            (Field::Blizzard, flag_text(self.blizzard)),
            (Field::Meteor, flag_text(self.meteor)),
        ]
    }

    /// This state with every unread part taken from `earlier`.
    fn filled_from(self, earlier: &WorldState) -> WorldState {
        let keep = |new: String, old: &String| if new.is_empty() { old.clone() } else { new };
        let mut layers = self.layers;
        for (layer, old) in layers.iter_mut().zip(&earlier.layers) {
            *layer = keep(std::mem::take(layer), old);
        }
        WorldState {
            weather: keep(self.weather, &earlier.weather),
            layers,
            cycle: keep(self.cycle, &earlier.cycle),
            season: keep(self.season, &earlier.season),
            event: keep(self.event, &earlier.event),
            admin_event: keep(self.admin_event, &earlier.admin_event),
            blizzard: self.blizzard.or(earlier.blizzard),
            meteor: self.meteor.or(earlier.meteor),
            spawns: self.spawns.or_else(|| earlier.spawns.clone()),
        }
    }

    /// One line for the Main tab: "Rain · Night · Autumn · Shiny Surge · Whales, Orcas".
    /// Parts that are unread or "None" are left out.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let texts = [&self.weather, &self.layers[0], &self.layers[1], &self.layers[2], &self.layers[3]];
        parts.extend(texts.into_iter().filter(|text| is_something(text)).cloned());
        parts.extend(self.blizzard.unwrap_or(false).then(|| "Blizzard".to_string()));
        parts.extend(self.meteor.unwrap_or(false).then(|| "Meteor".to_string()));
        parts.extend([&self.cycle, &self.season, &self.event, &self.admin_event].into_iter().filter(|text| is_something(text)).cloned());
        let spawns = self.spawns.as_deref().unwrap_or_default();
        if !spawns.is_empty() {
            parts.push(spawns.join(", "));
        }
        parts.join(SEPARATOR)
    }

    #[cfg(any(test, feature = "dev-tools"))]
    /// The whole state, one part per line, for the `world` command.
    pub fn report(&self) -> String {
        let shown = |text: &str| if text.is_empty() { "not read".to_string() } else { text.to_string() };
        let mut lines: Vec<String> = self.parts().iter().map(|(field, text)| format!("{:<24}{}", field.label(), shown(text))).collect();
        let spawns = match self.spawns.as_deref() {
            None => "not read".to_string(),
            Some([]) => "none".to_string(),
            Some(names) => names.join(", "),
        };
        lines.push(format!("{:<24}{spawns}", "Hunts and migrations"));
        lines.join("\n")
    }
}

/// A change between two reads of the world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldEvent {
    /// A hunt or migration zone is there. `at_attach`: it was already there at the first read.
    SpawnStarted { name: String, at_attach: bool },
    SpawnEnded(String),
    Changed { field: Field, from: String, to: String },
}

impl WorldEvent {
    pub fn log_line(&self) -> String {
        match self {
            WorldEvent::SpawnStarted { name, at_attach: true } => format!("Hunt Detect: {name} is running"),
            WorldEvent::SpawnStarted { name, at_attach: false } => format!("Hunt Detect: {name} started"),
            WorldEvent::SpawnEnded(name) => format!("Hunt Detect: {name} ended"),
            WorldEvent::Changed { field, from, to } => format!("Hunt Detect: {} changed from {from} to {to}", field.label()),
        }
    }
}

/// Compares each read of the world with what is known, and keeps what is known.
#[derive(Default)]
pub struct WorldWatch {
    known: Option<WorldState>,
    /// Running spawns that the latest reads did not show, with how many reads in a row missed them.
    missed: Vec<(String, u32)>,
}

impl WorldWatch {
    /// What is known of the world: the last read, with unread parts kept from earlier reads.
    pub fn state(&self) -> Option<&WorldState> {
        self.known.as_ref()
    }

    /// Takes one read and returns what changed. The first read only reports the spawns that are running.
    pub fn observe(&mut self, read: WorldState) -> Vec<WorldEvent> {
        let Some(known) = self.known.take() else {
            let running = read.spawns.clone().unwrap_or_default();
            self.known = Some(read);
            return running.into_iter().map(|name| WorldEvent::SpawnStarted { name, at_attach: true }).collect();
        };
        let seen_spawns = read.spawns.clone();
        let mut next = read.filled_from(&known);
        let mut events = changes(&known, &next);
        if let Some(seen) = seen_spawns {
            // A zone not known before is a start even when no earlier read got the zones at all.
            let at_attach = known.spawns.is_none();
            let before = known.spawns.unwrap_or_default();
            let (running, spawn_events) = self.spawns_after(&before, seen, at_attach);
            next.spawns = Some(running);
            events.extend(spawn_events);
        }
        self.known = Some(next);
        events
    }

    /// The running spawns after a read that saw `seen`. A spawn that is missing stays until it was
    /// missing `MISSES_TO_END` reads in a row, so one bad read ends nothing.
    fn spawns_after(&mut self, before: &[String], seen: Vec<String>, at_attach: bool) -> (Vec<String>, Vec<WorldEvent>) {
        let mut events = Vec::new();
        let mut running: BTreeSet<String> = BTreeSet::new();
        let mut missed = Vec::new();
        for name in before {
            if seen.contains(name) {
                running.insert(name.clone());
                continue;
            }
            let misses = self.missed.iter().find(|(known, _)| known == name).map_or(0, |(_, count)| *count) + 1;
            if misses >= MISSES_TO_END {
                events.push(WorldEvent::SpawnEnded(name.clone()));
            } else {
                missed.push((name.clone(), misses));
                running.insert(name.clone());
            }
        }
        for name in seen {
            if !before.contains(&name) {
                events.push(WorldEvent::SpawnStarted { name: name.clone(), at_attach });
            }
            running.insert(name);
        }
        self.missed = missed;
        (running.into_iter().collect(), events)
    }
}

/// The parts whose text differs between two states. A part unread on either side is no change.
fn changes(before: &WorldState, after: &WorldState) -> Vec<WorldEvent> {
    let pairs = before.parts().into_iter().zip(after.parts());
    pairs
        .filter(|((_, from), (_, to))| !from.is_empty() && !to.is_empty() && from != to)
        .map(|((field, from), (_, to))| WorldEvent::Changed { field, from, to })
        .collect()
}

/// One child of `Workspace.zones.fishing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneChild {
    pub name: String,
    pub has_abundance: bool,
}

/// The names of the event spawns among the fishing zones, sorted, each once.
/// A map zone carries an `Abundance` value on its parts and its name usually repeats, once per part.
/// A name none of whose children carries `Abundance` is an event spawn: a hunt or a migration.
pub fn event_spawns(children: &[ZoneChild]) -> Vec<String> {
    let readable = |child: &&ZoneChild| !child.name.is_empty() && child.name != UNREADABLE_NAME;
    let map_zones: BTreeSet<&str> = children.iter().filter(readable).filter(|child| child.has_abundance).map(|child| child.name.as_str()).collect();
    let spawns: BTreeSet<&str> = children.iter().filter(readable).map(|child| child.name.as_str()).filter(|name| !map_zones.contains(name)).collect();
    spawns.into_iter().map(str::to_string).collect()
}

/// A value as it may be shown: trimmed, and empty when it reads as garbage.
fn clean(text: String) -> String {
    let text = text.trim();
    let sane = text.len() <= VALUE_MAX && !text.chars().any(char::is_control);
    if sane { text.to_string() } else { String::new() }
}

/// The children of `parent` with their names, read once.
fn named_children(game: &Game, parent: usize) -> Vec<(usize, String)> {
    game.children(parent).into_iter().map(|child| (child, game.name(child))).collect()
}

fn find(children: &[(usize, String)], name: &str) -> Option<usize> {
    children.iter().find(|(_, child)| child == name).map(|(address, _)| *address)
}

/// Reads the world state once. None when the game has no `ReplicatedStorage.world` to read.
/// Only the values named here are read: the server's `region_*` values are never touched.
pub fn read(game: &Game) -> Option<WorldState> {
    let data_model = game.data_model()?;
    let storage = game.child_of_class(data_model, "ReplicatedStorage")?;
    let world = named_children(game, game.child_named(storage, "world")?);
    let text = |children: &[(usize, String)], name: &str| find(children, name).map_or_else(String::new, |value| clean(game.string_value(value)));
    let flag = |name: &str| find(&world, name).and_then(|value| game.bool_value(value));
    let weather_layers = find(&world, "weather").map_or_else(Vec::new, |weather| named_children(game, weather));
    Some(WorldState {
        weather: text(&world, "weather"),
        layers: LAYER_NAMES.map(|layer| text(&weather_layers, layer)),
        cycle: text(&world, "cycle"),
        season: text(&world, "season"),
        event: text(&world, "event"),
        admin_event: text(&world, "admin_event"),
        blizzard: flag("blizzard_active"),
        meteor: flag("meteor_active"),
        spawns: read_spawns(game, data_model),
    })
}

/// The event spawns under `Workspace.zones.fishing`. None when the zones cannot be read or there are none,
/// which a loaded map never has.
fn read_spawns(game: &Game, data_model: usize) -> Option<Vec<String>> {
    let workspace = game.child_of_class(data_model, "Workspace")?;
    let fishing = game.child_named(game.child_named(workspace, "zones")?, "fishing")?;
    let children: Vec<ZoneChild> = named_children(game, fishing)
        .into_iter()
        .map(|(zone, name)| ZoneChild { name: clean(name), has_abundance: game.child_named(zone, "Abundance").is_some() })
        .collect();
    (!children.is_empty()).then(|| event_spawns(&children))
}

/// Reads the world of Roblox `pid` on the calling thread, which attaches for itself as every thread must.
pub fn read_live(pid: u32, table: &Offsets) -> Option<WorldState> {
    let process = Process::attach(pid).ok()?;
    read(&Game { process, offsets: table.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakegame::Tree;

    fn zone(name: &str, has_abundance: bool) -> ZoneChild {
        ZoneChild { name: name.to_string(), has_abundance }
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn state(event: &str, spawns: &[&str]) -> WorldState {
        WorldState {
            weather: "Rain".into(),
            layers: [NOTHING.into(), NOTHING.into(), NOTHING.into(), "Aurora Borealis".into()],
            cycle: "Night".into(),
            season: "Autumn".into(),
            event: event.into(),
            admin_event: NOTHING.into(),
            blizzard: Some(false),
            meteor: Some(false),
            spawns: Some(names(spawns)),
        }
    }

    fn started(name: &str) -> WorldEvent {
        WorldEvent::SpawnStarted { name: name.into(), at_attach: false }
    }

    #[test]
    fn given_map_zones_and_two_migrations_when_classified_then_only_the_migrations_are_event_spawns() {
        let mut children: Vec<ZoneChild> = (0..29).map(|_| zone("North Pole", true)).collect();
        children.push(zone("Whales", false));
        children.push(zone("Orcas", false));
        assert_eq!(event_spawns(&children), names(&["Orcas", "Whales"]));
    }

    #[test]
    fn given_a_map_zone_with_one_part_when_classified_then_its_abundance_keeps_it_a_map_zone() {
        assert_eq!(event_spawns(&[zone("Lone Rock", true), zone("Megalodon Default", false)]), names(&["Megalodon Default"]));
    }

    #[test]
    fn given_a_map_zone_part_that_lacks_abundance_when_another_part_has_it_then_it_is_still_a_map_zone() {
        assert_eq!(event_spawns(&[zone("Ocean", true), zone("Ocean", false), zone("Ocean", true)]), Vec::<String>::new());
    }

    #[test]
    fn given_an_event_spawn_with_several_parts_when_classified_then_it_is_listed_once() {
        assert_eq!(event_spawns(&[zone("Orcas", false), zone("Orcas", false)]), names(&["Orcas"]));
    }

    #[test]
    fn given_unreadable_zone_names_when_classified_then_they_are_left_out() {
        assert_eq!(event_spawns(&[zone("", false), zone(UNREADABLE_NAME, false)]), Vec::<String>::new());
    }

    #[test]
    fn given_a_first_read_when_spawns_are_running_then_they_are_reported_as_running_and_nothing_else() {
        let mut watch = WorldWatch::default();
        let events = watch.observe(state("Shiny Surge", &["Whales"]));
        assert_eq!(events, vec![WorldEvent::SpawnStarted { name: "Whales".into(), at_attach: true }]);
        assert_eq!(watch.state(), Some(&state("Shiny Surge", &["Whales"])));
    }

    #[test]
    fn given_a_known_world_when_a_new_zone_name_appears_then_a_hunt_started() {
        let mut watch = WorldWatch::default();
        watch.observe(state(NOTHING, &["Whales"]));
        assert_eq!(watch.observe(state(NOTHING, &["Megalodon", "Whales"])), vec![started("Megalodon")]);
        assert_eq!(watch.observe(state(NOTHING, &["Megalodon", "Whales"])), Vec::new(), "a start is reported once");
    }

    #[test]
    fn given_a_running_hunt_when_its_zone_is_gone_for_two_reads_then_it_ended() {
        let mut watch = WorldWatch::default();
        watch.observe(state(NOTHING, &["Orcas", "Whales"]));
        assert_eq!(watch.observe(state(NOTHING, &["Whales"])), Vec::new(), "one read without it may be a bad read");
        assert_eq!(watch.state().and_then(|known| known.spawns.clone()), Some(names(&["Orcas", "Whales"])));
        assert_eq!(watch.observe(state(NOTHING, &["Whales"])), vec![WorldEvent::SpawnEnded("Orcas".into())]);
        assert_eq!(watch.state().and_then(|known| known.spawns.clone()), Some(names(&["Whales"])));
    }

    #[test]
    fn given_a_hunt_missing_from_one_read_when_it_is_back_then_nothing_is_reported() {
        let mut watch = WorldWatch::default();
        watch.observe(state(NOTHING, &["Orcas"]));
        assert_eq!(watch.observe(state(NOTHING, &[])), Vec::new());
        assert_eq!(watch.observe(state(NOTHING, &["Orcas"])), Vec::new());
        assert_eq!(watch.observe(state(NOTHING, &[])), Vec::new(), "the count of misses started over");
    }

    #[test]
    fn given_a_known_world_when_the_server_event_changes_then_the_change_names_both_values() {
        let mut watch = WorldWatch::default();
        watch.observe(state(NOTHING, &[]));
        let events = watch.observe(state("Shiny Surge", &[]));
        assert_eq!(events, vec![WorldEvent::Changed { field: Field::Event, from: NOTHING.into(), to: "Shiny Surge".into() }]);
        assert!(Field::Event.is_server_event() && Field::AdminEvent.is_server_event() && !Field::Weather.is_server_event());
    }

    #[test]
    fn given_a_known_world_when_a_weather_layer_and_a_flag_change_then_each_is_reported() {
        let mut watch = WorldWatch::default();
        watch.observe(state(NOTHING, &[]));
        let mut next = state(NOTHING, &[]);
        next.weather = "Clear".into();
        next.layers[3] = NOTHING.into();
        next.blizzard = Some(true);
        let events = watch.observe(next);
        let change = |field, from: &str, to: &str| WorldEvent::Changed { field, from: from.into(), to: to.into() };
        assert_eq!(
            events,
            vec![
                change(Field::Weather, "Rain", "Clear"),
                change(Field::Meteorological, "Aurora Borealis", NOTHING),
                change(Field::Blizzard, "off", "on"),
            ]
        );
    }

    #[test]
    fn given_a_read_with_parts_missing_when_observed_then_the_known_parts_stay_and_nothing_changed() {
        let mut watch = WorldWatch::default();
        watch.observe(state("Shiny Surge", &["Whales"]));
        assert_eq!(watch.observe(WorldState::default()), Vec::new());
        assert_eq!(watch.state(), Some(&state("Shiny Surge", &["Whales"])));
        assert_eq!(watch.observe(state("Shiny Surge", &["Whales"])), Vec::new());
    }

    #[test]
    fn given_zones_unread_at_first_when_a_later_read_gets_them_then_the_spawns_count_as_already_running() {
        let mut watch = WorldWatch::default();
        watch.observe(WorldState { spawns: None, ..state(NOTHING, &[]) });
        let events = watch.observe(state(NOTHING, &["Whales"]));
        assert_eq!(events, vec![WorldEvent::SpawnStarted { name: "Whales".into(), at_attach: true }]);
    }

    #[test]
    fn given_a_full_state_when_summarised_then_the_line_is_compact_and_skips_none() {
        assert_eq!(
            state("Shiny Surge", &["Whales", "Orcas"]).summary(),
            "Rain \u{b7} Aurora Borealis \u{b7} Night \u{b7} Autumn \u{b7} Shiny Surge \u{b7} Whales, Orcas"
        );
        let mut quiet = state(NOTHING, &[]);
        quiet.layers[3] = NOTHING.into();
        quiet.blizzard = Some(true);
        assert_eq!(quiet.summary(), "Rain \u{b7} Blizzard \u{b7} Night \u{b7} Autumn");
        assert_eq!(WorldState::default().summary(), "");
    }

    #[test]
    fn given_events_when_logged_then_each_line_says_what_happened() {
        assert_eq!(started("Megalodon").log_line(), "Hunt Detect: Megalodon started");
        assert_eq!(WorldEvent::SpawnEnded("Orcas".into()).log_line(), "Hunt Detect: Orcas ended");
        let change = WorldEvent::Changed { field: Field::Event, from: NOTHING.into(), to: "Shiny Surge".into() };
        assert_eq!(change.log_line(), "Hunt Detect: Server event changed from None to Shiny Surge");
    }

    /// A fake Fisch game with a world like the one in docs/HUNTS.md, and a region value that must not be read.
    fn world_tree() -> Tree {
        let mut tree = Tree::fisch();
        let storage = tree.add(0, "ReplicatedStorage", "ReplicatedStorage");
        let world = tree.add(storage, "Configuration", "world");
        let weather = tree.add_string_value(world, "weather", "Rain");
        for (layer, value) in [("squall", NOTHING), ("astral", "Abyssal Alignment"), ("sovereign", NOTHING), ("meteorological", "Aurora Borealis")] {
            tree.add_string_value(weather, layer, value);
        }
        tree.add_string_value(world, "cycle", "Night");
        tree.add_string_value(world, "season", "Autumn");
        tree.add_string_value(world, "event", "Shiny Surge");
        tree.add_string_value(world, "admin_event", NOTHING);
        tree.add_string_value(world, "region_code", "Secretland");
        tree.add_bool_value(world, "blizzard_active", true);
        tree.add_bool_value(world, "meteor_active", false);
        let zones = tree.add(tree.workspace, "Folder", "zones");
        let fishing = tree.add(zones, "Folder", "fishing");
        for _ in 0..3 {
            let part = tree.add(fishing, "Part", "North Pole");
            tree.add_string_value(part, "Abundance", "");
        }
        for name in ["Whales", "Orcas"] {
            let spawn = tree.add(fishing, "Part", name);
            tree.add(spawn, "Folder", "spawns");
        }
        tree
    }

    #[test]
    fn given_a_game_with_a_world_when_read_then_every_value_and_the_event_spawns_come_back() {
        let (game, _baked) = world_tree().bake();
        let read = read(&game).expect("a world");
        assert_eq!(read.weather, "Rain");
        assert_eq!(read.layers, [NOTHING.to_string(), "Abyssal Alignment".into(), NOTHING.into(), "Aurora Borealis".into()]);
        assert_eq!((read.cycle.as_str(), read.season.as_str(), read.event.as_str(), read.admin_event.as_str()), ("Night", "Autumn", "Shiny Surge", NOTHING));
        assert_eq!((read.blizzard, read.meteor), (Some(true), Some(false)));
        assert_eq!(read.spawns, Some(names(&["Orcas", "Whales"])));
    }

    #[test]
    fn given_a_world_with_a_region_value_when_read_then_no_text_of_the_state_holds_it() {
        let (game, _baked) = world_tree().bake();
        let read = read(&game).expect("a world");
        assert!(!format!("{read:?}").contains("Secretland"));
        assert!(!read.report().contains("Secretland") && !read.report().to_lowercase().contains("region"));
        assert!(!read.summary().contains("Secretland"));
    }

    #[test]
    fn given_a_game_without_a_world_when_read_then_there_is_nothing_and_no_panic() {
        let (game, _baked) = Tree::fisch().bake();
        assert_eq!(read(&game), None);
    }

    #[test]
    fn given_a_world_without_zones_when_read_then_the_spawns_are_unread() {
        let mut tree = Tree::fisch();
        let storage = tree.add(0, "ReplicatedStorage", "ReplicatedStorage");
        let world = tree.add(storage, "Configuration", "world");
        tree.add_string_value(world, "weather", "Clear");
        let (game, _baked) = tree.bake();
        let read = read(&game).expect("a world");
        assert_eq!((read.weather.as_str(), read.cycle.as_str(), read.blizzard, read.spawns), ("Clear", "", None, None));
    }

    #[test]
    fn given_a_garbage_value_when_cleaned_then_it_is_dropped() {
        assert_eq!(clean("  Rain ".into()), "Rain");
        assert_eq!(clean("x".repeat(VALUE_MAX + 1)), "");
        assert_eq!(clean("Ra\u{1}in".into()), "");
    }
}
