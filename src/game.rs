// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! Fisch as read from memory: the fishing loop's view of the game, the aquarium run's view, and the
//! cosmetic reads the GUI shows. Paths are from our own scrapes (docs/FINDINGS.md, docs/NOISEFORM.md).

use crate::aquarium::{AquariumGame, FoodCard};
use crate::catchinfo::{self, Announcement};
use crate::error::ReadFault;
use crate::fishing::{FishingGame, PowerRead, ReelBars, ReelState, ShakeButton};
use crate::instance::{Game, Rect, UNREADABLE_NAME};
use crate::reel::boss::{BossAttacks, Part, Place, View};
use crate::reel::{BeamSnapshot, BeamZone, Hazard, HazardKind, Note};
use crate::rod;
use crate::session::Session;
use crate::harpoon::{Gun, Pull, RoamingFish, HarpoonGame};

const ASSET_PREFIX: &str = "rbxassetid://";
/// Measured fall speed of a star, in track widths per second (FINDINGS.md: about 1640 px/s on an 827 px track).
const STAR_SPEED_TRACKS_PER_S: f32 = 2.0;
/// A star that would take longer than this to land is a garbage read.
const STAR_ETA_MAX_S: f32 = 5.0;
/// Most falling stars read in one tick.
const STARS_MAX: usize = 32;
/// Most falling Notes read in one tick. Usually no more than 3 fall at once.
const NOTES_MAX: usize = 16;
/// Float noise allowed around the 0 to 1 scale of the power bar.
const POWER_SCALE_SLACK: f32 = 0.01;
/// How far above the power bar the character is looked for.
const POWER_BAR_DEPTH: usize = 16;
/// Largest width, in pixels, the progress bar can have.
const PROGRESS_WIDTH_MAX: f32 = 100_000.0;
/// Most instances one aquarium search visits.
const SEARCH_MAX: usize = 2000;
const BUTTON_CLASSES: [&str; 2] = ["TextButton", "ImageButton"];
/// How deep the aquarium dump goes below the window, and its most lines.
const DUMP_DEPTH: usize = 8;
const DUMP_LINES: usize = 3000;
/// How deep the reel snapshot goes below PlayerGui.reel, and its most lines.
const REEL_SNAPSHOT_DEPTH: usize = 7;
const REEL_SNAPSHOT_LINES: usize = 1500;
/// What stands in a dump where the player's name was.
const PLAYER_MARK: &str = "<player>";
/// Matched in any letter case.
const CLAIM_TEXT: &str = "claim";
/// How far above a Claim label its button is looked for.
const CLAIM_BUTTON_DEPTH: usize = 8;

const HOTBAR: [&str; 2] = ["backpack", "hotbar"];
/// The inventory window (G), its Enchant Rod button and the "Enchant your Rod?" question.
const INVENTORY: [&str; 2] = ["backpack", "inventory"];
/// The least of a tile, in GUI pixels each way, the inventory window must show for the tile to be clicked.
const MIN_TILE_SHOWN: f32 = 20.0;
/// Under the hotbar: the held rod's "25% Power", for rods with a Power level.
const POWER_LABEL: [&str; 5] = ["Folder", "Frame", "powerbar", "bar", "powerLabel"];
/// "The Keepers Await", the game's prompt that asks which item to enchant.
const KEEPERS_PROMPT: [&str; 2] = ["PromptConfirmation", "Frame"];
/// The button text on that prompt that enchants the fishing rod.
const ENCHANT_ROD_LABEL: &str = "[Enchant Fishing Rod]";
/// The Equip button's text on the card of the rod in use.
const EQUIPPED_LABEL: &str = "[Equipped]";
const ROD_CARDS: [&str; 7] = ["hud", "safezone", "equipment", "Container", "Rods", "Main", "ScrollingFrame"];
const AQUARIUM_BUTTON: [&str; 4] = ["hud", "safezone", "topbar", "PersonalAquarium"];
const AQUARIUM_WINDOW: [&str; 3] = ["hud", "safezone", "PersonalAquarium"];
const FOOD_ROW: [&str; 6] = ["hud", "safezone", "PersonalAquarium", "More", "FishFood", "FoodList"];
/// Where the swimming fish are: rarity folders, each holding fish models with a `Hitbox` part.
const ROAMING_FISH: &str = "Workspace.active.roamingFish";
/// The harpoon minigame's ScreenGui, and its frame that holds the PULL button.
const MINIGAME: &str = "harpoonMinigame";
const SAFEZONE: &str = "safezone";
/// How a harpoon gun's name ends, such as "Steady Harpoon Gun".
const HARPOON_SUFFIX: &str = "Harpoon Gun";
/// Most roaming fish read in one tick.
const ROAMING_MAX: usize = 500;
/// The harpoon's crosshair dot under PlayerGui: a small Frame painted red over a fish in range, white otherwise.
const CROSSHAIR: [&str; 2] = ["HarpoonCrosshair", "Frame"];
/// Where a Frame keeps its BackgroundColor3 (three floats), found live. The offsets feed does not list it, so a
/// Roblox update may move it: then the dot reads as some other colour or not at all, and shots go on as before.
const BACKGROUND_COLOR_OFFSET: usize = 0x2D8;

/// An instance under PlayerGui that is read on every tick, so its address is remembered.
#[derive(Clone, Copy)]
struct Spot {
    slot: usize,
    path: &'static [&'static str],
}

const REEL: Spot = Spot { slot: 0, path: &["reel"] };
const TRACK: Spot = Spot { slot: 1, path: &["reel", "bar"] };
const FISH: Spot = Spot { slot: 2, path: &["reel", "bar", "fish"] };
const PLAYER_BAR: Spot = Spot { slot: 3, path: &["reel", "bar", "playerbar"] };
const PROGRESS_BAR: Spot = Spot { slot: 4, path: &["reel", "bar", "progress", "bar"] };
const SHAKE_GUI: Spot = Spot { slot: 5, path: &["shakeui"] };
const SHAKE_BUTTON: Spot = Spot { slot: 6, path: &["shakeui", "safezone", "default"] };
const ANNOUNCEMENTS: Spot = Spot { slot: 7, path: &["hud", "safezone", "announcements"] };
/// The Nuke minigame's needle. Its parent, the gauge (`Marker`), has a size on screen only while the minigame is
/// up; the ScreenGui itself is always there as a hidden template.
const NUKE_POINTER: Spot = Spot { slot: 8, path: &["NukeMinigame", "Center", "Marker", "Pointer"] };
const NUKE_FINISHED: Spot = Spot { slot: 9, path: &["NukeMinigame", "Center", "Finished"] };
const NUKE_SECONDS: Spot = Spot { slot: 10, path: &["NukeMinigame", "Center", "SecondTimer"] };
const NUKE_SUCCESS: Spot = Spot { slot: 11, path: &["NukeMinigame", "Success"] };
const NUKE_FAIL: Spot = Spot { slot: 12, path: &["NukeMinigame", "Fail"] };
const SPOTS: usize = 13;
/// Where the needle (an ImageLabel) keeps its Rotation in degrees, found live; and its render cache of the same
/// angle followed by its sine and cosine. Neither is in the offsets feed, so a Roblox update may move them: the
/// angle is then refused by `nuke::checked_angle` and nothing is pressed.
const ROTATION_OFFSET: usize = 0x32C;
const ROTATION_CACHE_OFFSET: usize = 0xD0;

/// Cosmetic details of the reel in progress.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReelExtras {
    pub icon: Option<String>,
    pub progress_speed: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Enchant {
    pub name: String,
    pub color: Option<[f32; 3]>,
    /// The line under the enchant, such as "Sanctified".
    pub affix: Option<String>,
}

/// The names of the special traits among (class, name) pairs: each ImageLabel is one trait.
pub fn trait_names(children: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (class, name) in children {
        let name = name.trim();
        let usable = class == "ImageLabel" && !name.is_empty() && name != UNREADABLE_NAME;
        if usable && !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// The enchant's name without the symbols the game decorates it with.
pub fn enchant_name(text: &str) -> Option<String> {
    let name = text.trim_matches(|character: char| !character.is_alphanumeric());
    (!name.is_empty()).then(|| name.to_string())
}

/// One stat line "Luck: 290%" as ("Luck", "290%"). None without a name and a value.
pub fn split_stat(text: &str) -> Option<(String, String)> {
    let (name, value) = text.split_once(": ")?;
    let (name, value) = (name.trim(), value.trim());
    (!name.is_empty() && !value.is_empty()).then(|| (name.to_string(), value.to_string()))
}

/// The number in `rbxassetid://<digits>`.
pub fn asset_id(image: &str) -> Option<u64> {
    let digits = image.trim().strip_prefix(ASSET_PREFIX)?;
    let all_digits = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    if all_digits { digits.parse().ok() } else { None }
}

/// Centre and width of `inner` along x, as fractions of `track`.
pub fn track_fraction(inner: Rect, track: Rect) -> Option<(f32, f32)> {
    if !(inner.w > 0.0 && track.w > 0.0) {
        return None;
    }
    let centre = (inner.x + inner.w / 2.0 - track.x) / track.w;
    let width = inner.w / track.w;
    (centre.is_finite() && width.is_finite()).then_some((centre, width))
}

fn centre(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

/// Seconds until a falling star lands on its spot.
pub fn star_eta(star: Rect, spot: Rect, track_width: f32) -> Option<f32> {
    let (from, to) = (centre(star), centre(spot));
    let distance = (from.0 - to.0).hypot(from.1 - to.1);
    let eta = distance / (STAR_SPEED_TRACKS_PER_S * track_width);
    (0.0..=STAR_ETA_MAX_S).contains(&eta).then_some(eta)
}

/// A Note as a place on the track: its centre x as a share of the track, its width, and how far its centre is above
/// the track's centre in track widths. Measuring from the track keeps it right when the whole GUI moves.
pub fn note_on_track(note: Rect, track: Rect) -> Option<Note> {
    let (x, width) = track_fraction(note, track)?;
    let height = (centre(track).1 - centre(note).1) / track.w;
    height.is_finite().then_some(Note { x, width, height })
}

/// What the character holds.
enum Hand {
    /// The character could not be read.
    Unknown,
    Empty,
    Tool { instance: usize, name: String },
}

pub struct MemoryGame {
    game: Game,
    session: Session,
    /// Addresses of the `Spot`s, 0 for none. Each is confirmed with `Game::is_path` before use.
    remembered: [usize; SPOTS],
    /// The Frame the cast power is read from, 0 for none. The game builds a new one for every cast.
    power_bar: usize,
    /// PlayerGui as the session check of the tick in progress found it. None outside a tick.
    tick_root: Option<usize>,
    boss: BossAttacks,
}

impl MemoryGame {
    pub fn new(game: Game) -> Self {
        Self { game, session: Session::new(), remembered: [0; SPOTS], power_bar: 0, tick_root: None, boss: BossAttacks::default() }
    }

    /// Ends the tick that `check_session` began: the next read looks PlayerGui up again.
    pub fn end_tick(&mut self) {
        self.tick_root = None;
    }

    /// PlayerGui: the one the tick's session check found, otherwise looked up now.
    fn root(&mut self) -> Option<usize> {
        self.tick_root.or_else(|| self.session.player_gui(&self.game))
    }

    pub fn game(&self) -> &Game {
        &self.game
    }

    fn walk(&self, root: usize, names: &[&str]) -> Option<usize> {
        names.iter().try_fold(root, |current, name| self.game.child_named(current, name))
    }

    /// An instance under PlayerGui that is read rarely, looked up from the top every time.
    fn gui(&mut self, names: &[&str]) -> Option<usize> {
        let root = self.root()?;
        self.walk(root, names)
    }

    fn spot(&mut self, spot: Spot) -> Option<usize> {
        let root = self.root()?;
        if !self.game.is_path(self.remembered[spot.slot], root, spot.path) {
            self.remembered[spot.slot] = self.walk(root, spot.path).unwrap_or(0);
        }
        let address = self.remembered[spot.slot];
        (address != 0).then_some(address)
    }

    /// The rectangle of an instance that is not hidden. A rectangle that makes no sense is a fault.
    fn shown_rect(&self, instance: usize, what: &'static str) -> Result<Option<Rect>, ReadFault> {
        if self.game.visible(instance) == Some(false) {
            return Ok(None);
        }
        self.game.sane_rect(instance).map(Some).ok_or(ReadFault::BadValue(what))
    }

    fn named_children(&self, instance: usize) -> Vec<(usize, String)> {
        self.game.children(instance).into_iter().map(|child| (child, self.game.name(child))).collect()
    }

    fn bars(&mut self, reel: usize) -> Result<Option<ReelBars>, ReadFault> {
        let (Some(track), Some(fish_frame), Some(player_bar)) = (self.spot(TRACK), self.spot(FISH), self.spot(PLAYER_BAR)) else {
            return Ok(None);
        };
        let Some(track_rect) = self.shown_rect(track, "the reel track")? else {
            return Ok(None);
        };
        let Some(fish_rect) = self.shown_rect(fish_frame, "the fish")? else {
            return Ok(None);
        };
        let Some(bar_rect) = self.shown_rect(player_bar, "the player bar")? else {
            return Ok(None);
        };
        const BAD_TRACK: ReadFault = ReadFault::BadValue("the reel track");
        let (fish, _) = track_fraction(fish_rect, track_rect).ok_or(BAD_TRACK)?;
        let (bar_center, bar_width) = track_fraction(bar_rect, track_rect).ok_or(BAD_TRACK)?;
        let parts = self.named_children(track);
        let beams = self.beams(reel, (&parts, track_rect));
        let mut hazards = self.hazards(&parts, track_rect);
        hazards.extend(self.boss_attacks(reel, (&parts, track_rect)));
        let notes = self.notes(&parts, track_rect);
        // Resonance is only looked for while Notes fall, so other rods pay nothing for it.
        let resonance = !notes.is_empty() && self.resonance(fish_frame);
        Ok(Some(ReelBars { fish, bar_center, bar_width, known_destination: None, beams, hazards, notes, resonance }))
    }

    /// Pinion's Aria's falling Notes: the shown ImageLabels under `reel.bar.noteContainer`. Empty without the
    /// container, as for every other rod. A Note that cannot be read is left out, never a fault.
    fn notes(&self, parts: &[(usize, String)], track: Rect) -> Vec<Note> {
        let Some(&(container, _)) = parts.iter().find(|(_, name)| name == "noteContainer") else {
            return Vec::new();
        };
        let children = self.game.children(container).into_iter().take(NOTES_MAX);
        children.filter_map(|child| self.note(child, track)).collect()
    }

    fn note(&self, note: usize, track: Rect) -> Option<Note> {
        if self.game.class(note) != "ImageLabel" || self.game.visible(note) != Some(true) {
            return None;
        }
        note_on_track(self.game.sane_rect(note)?, track)
    }

    /// True while any `resonanceNote` on the fish is shown. They are looked for on the fish frame and on its
    /// `icon`, as which of the two holds them is not certain.
    fn resonance(&self, fish: usize) -> bool {
        let holders = std::iter::once(fish).chain(self.game.child_named(fish, "icon"));
        holders.flat_map(|holder| self.game.children(holder)).any(|child| {
            self.game.name(child).starts_with("resonanceNote") && self.game.visible(child) == Some(true)
        })
    }

    /// The Noiseform state. `track` is the track's children and its rectangle.
    fn beams(&self, reel: usize, track: (&[(usize, String)], Rect)) -> Option<BeamSnapshot> {
        let (parts, track_rect) = track;
        let zones: Vec<BeamZone> = parts.iter().filter(|(_, name)| name == "beamZone").filter_map(|&(zone, _)| self.beam_zone(zone, track_rect)).collect();
        let lasers = parts.iter().any(|(_, name)| name == "Laser");
        let warnings = self.beam_warnings(reel);
        (!warnings.is_empty() || !zones.is_empty() || lasers).then_some(BeamSnapshot { warnings, zones, lasers })
    }

    fn beam_warnings(&self, reel: usize) -> Vec<u64> {
        let warnings = self.named_children(reel).into_iter().filter(|(_, name)| name.starts_with("BeamWarning"));
        warnings.filter(|&(warning, _)| self.game.visible(warning) == Some(true)).filter_map(|(warning, _)| asset_id(&self.game.image(warning))).collect()
    }

    fn beam_zone(&self, zone: usize, track: Rect) -> Option<BeamZone> {
        if self.game.class(zone) != "Frame" {
            return None;
        }
        let (centre, width) = track_fraction(self.game.abs_rect(zone)?, track)?;
        let symbol = asset_id(&self.game.image(self.game.child_named(zone, "Symbol")?))?;
        Some(BeamZone { x: centre - width / 2.0, width, symbol })
    }

    fn hazards(&self, parts: &[(usize, String)], track: Rect) -> Vec<Hazard> {
        let spots = parts.iter().filter(|(_, name)| name == "starTemplate").take(STARS_MAX);
        spots.filter_map(|&(spot, _)| self.star(spot, track)).collect()
    }

    /// A boss's swords, arrows and spears that have not struck yet.
    fn boss_attacks(&mut self, reel: usize, track: (&[(usize, String)], Rect)) -> Vec<Hazard> {
        let (parts, track_rect) = track;
        let images = self.named_children(reel).into_iter().filter(|(_, name)| name == "ImageLabel").map(|(id, _)| (id, Place::Screen));
        let frames = parts.iter().filter(|(_, name)| name == "Frame").map(|&(id, _)| (id, Place::Track));
        let shown = images.chain(frames).filter_map(|(id, place)| Some(Part { id, place, rect: self.game.abs_rect(id)? }));
        let shown: Vec<Part> = shown.collect();
        // The screen size is only read while something shows, so an ordinary reel pays nothing for it.
        let screen = if shown.is_empty() { None } else { self.game.viewport_size() };
        self.boss.read(std::time::Instant::now(), &shown, View { track: track_rect, screen: screen.unwrap_or_default() })
    }

    /// A star that has not landed yet. One that cannot be read is left out, never a fault.
    fn star(&self, spot: usize, track: Rect) -> Option<Hazard> {
        let explode = self.game.child_named(spot, "explode")?;
        if self.game.visible(explode)? {
            return None;
        }
        let spot_rect = self.game.abs_rect(spot)?;
        let star_rect = self.game.abs_rect(self.game.child_named(spot, "star")?)?;
        let (centre, width) = track_fraction(spot_rect, track)?;
        Some(Hazard { x: centre - width / 2.0, width, eta: star_eta(star_rect, spot_rect, track.w), kind: HazardKind::Star })
    }

    fn progress(&mut self) -> Result<Option<f32>, ReadFault> {
        let Some(bar) = self.spot(PROGRESS_BAR) else {
            return Ok(None);
        };
        const BAD_TRACK: ReadFault = ReadFault::BadValue("the progress track");
        let parent = self.game.parent(bar).ok_or(BAD_TRACK)?;
        if self.game.visible(parent) == Some(false) {
            return Ok(None);
        }
        let parent_rect = self.game.sane_rect(parent).ok_or(BAD_TRACK)?;
        let width = self.raw_width(bar).filter(|width| (0.0..=PROGRESS_WIDTH_MAX).contains(width));
        let width = width.ok_or(ReadFault::BadValue("the progress bar"))?;
        Ok(Some((width / parent_rect.w * 100.0).clamp(0.0, 100.0)))
    }

    /// The width as stored. Zero is a legal width for the progress bar, so `abs_rect` cannot be used.
    fn raw_width(&self, instance: usize) -> Option<f32> {
        let offset = *self.game.offsets.get("AbsoluteSize")?;
        self.game.process.read_f32(instance.wrapping_add(offset))
    }

    fn power_bar_is_good(&self, character: usize) -> bool {
        if self.power_bar == 0 || self.game.name(self.power_bar) != "bar" {
            return false;
        }
        let mut current = self.power_bar;
        let mut passed_power = false;
        for _ in 0..POWER_BAR_DEPTH {
            let Some(parent) = self.game.parent(current) else {
                return false;
            };
            if parent == character {
                return passed_power;
            }
            passed_power |= self.game.name(parent) == "power";
            current = parent;
        }
        false
    }

    fn find_power_bar(&self, character: usize) -> Option<usize> {
        let power = self.walk(character, &["HumanoidRootPart", "power"])?;
        self.game.descendant_frame_named(power, "bar")
    }

    fn hand(&mut self) -> Hand {
        let Some(character) = self.session.character(&self.game) else {
            return Hand::Unknown;
        };
        let classes: Vec<(usize, String)> = self.game.children(character).into_iter().map(|child| (child, self.game.class(child))).collect();
        if !classes.iter().any(|(_, class)| class == "Humanoid") {
            return Hand::Unknown;
        }
        let Some(&(tool, _)) = classes.iter().find(|(_, class)| class == "Tool") else {
            return Hand::Empty;
        };
        let name = self.game.name(tool);
        if name.is_empty() || name == UNREADABLE_NAME { Hand::Unknown } else { Hand::Tool { instance: tool, name } }
    }

    fn hotbar_texts(&mut self) -> Vec<String> {
        let Some(hotbar) = self.gui(&HOTBAR) else {
            return Vec::new();
        };
        let slots = self.game.children(hotbar).into_iter().filter(|&slot| self.game.class(slot) == "ImageButton" && self.game.name(slot) == "ItemTemplate");
        slots.map(|slot| self.game.child_named(slot, "ItemName").map(|label| self.game.text(label)).unwrap_or_default()).collect()
    }

    fn rod_slot_text(&mut self) -> Option<String> {
        let texts = self.hotbar_texts();
        rod::rod_slot_text(texts.iter().map(String::as_str))
    }

    /// Whether the tool is built like a rod: it carries the rod's client script.
    fn has_rod_structure(&self, tool: usize) -> bool {
        self.game.child_named(tool, "rodClient").is_some_and(|script| self.game.class(script) == "LocalScript")
    }

    fn has_harpoon_structure(&self, tool: usize) -> bool {
        self.game.child_named(tool, "harpoonClient").is_some_and(|script| self.game.class(script) == "LocalScript")
    }

    pub fn is_hotbar_populated(&mut self) -> bool {
        self.hotbar_texts().iter().any(|text| !text.trim().is_empty())
    }

    pub fn equipped_tool_name(&mut self) -> Option<String> {
        match self.hand() {
            Hand::Tool { name, .. } => Some(name),
            Hand::Unknown | Hand::Empty => None,
        }
    }

    /// The held tool's name, or the hotbar's rod slot text with nothing in hand. Nothing is matched against a list.
    pub fn rod_name(&mut self) -> Option<String> {
        self.equipped_tool_name().or_else(|| self.rod_slot_text())
    }

    /// The names of the rods the player owns: the Frames of the rod cards list. None when the list cannot be read.
    pub fn owned_rods(&mut self) -> Option<Vec<String>> {
        let cards = self.gui(&ROD_CARDS)?;
        let rods: Vec<String> = self
            .named_children(cards)
            .into_iter()
            .filter(|(card, name)| !name.is_empty() && name != UNREADABLE_NAME && self.game.class(*card) == "Frame")
            .map(|(_, name)| name)
            .collect();
        (!rods.is_empty()).then_some(rods)
    }

    /// The rod whose card says "[Equipped]": the rod in use even while another item is held.
    pub fn equipped_rod_card(&mut self) -> Option<String> {
        let cards = self.gui(&ROD_CARDS)?;
        self.named_children(cards).into_iter().find_map(|(card, name)| {
            let equipped = self.descendants(card).into_iter().any(|node| self.game.text(node).trim() == "[Equipped]");
            (equipped && !name.is_empty() && name != UNREADABLE_NAME).then_some(name)
        })
    }

    pub fn rod_enchants(&mut self, rod: &str) -> Vec<Enchant> {
        let Some(cards) = self.gui(&ROD_CARDS) else {
            return Vec::new();
        };
        let Some(list) = self.walk(cards, &[rod, "Rod", "Enchants"]).or_else(|| self.walk(cards, &[rod, "Enchants"])) else {
            return Vec::new();
        };
        // `secondary` and `affix_line` sit in the sibling `detail` frame (older layouts hung them under `enchant`).
        let detail = self.game.child_named(list, "detail");
        let shown = |game: &Self, parent: Option<usize>, name: &str| {
            parent.and_then(|parent| game.game.child_named(parent, name)).filter(|&line| game.game.visible(line) != Some(false))
        };
        let labels: Vec<usize> =
            self.named_children(list).into_iter().filter(|(_, name)| name == "enchant").map(|(label, _)| label).collect();
        let mut found = Vec::new();
        for label in labels {
            let affix = shown(self, detail, "affix_line").or_else(|| shown(self, Some(label), "affix_line"));
            let affix = affix.map(|line| rod::normalize_rod_text(&self.game.text(line))).filter(|text| !text.is_empty());
            if let Some(name) = enchant_name(&self.game.text(label)) {
                found.push(Enchant { name, color: self.game.text_color(label), affix });
            }
            let second = shown(self, detail, "secondary").or_else(|| shown(self, Some(label), "secondary"));
            if let Some((second, name)) = second.and_then(|line| Some((line, enchant_name(&self.game.text(line))?))) {
                found.push(Enchant { name, color: self.game.text_color(second), affix: None });
            }
        }
        found
    }

    /// The rod's live stats from its card, in the game's order: (name, value) split at the first ": ".
    pub fn rod_stats(&mut self, rod: &str) -> Vec<(String, String)> {
        let Some(cards) = self.gui(&ROD_CARDS) else {
            return Vec::new();
        };
        let Some(list) = self.walk(cards, &[rod, "Stats"]) else {
            return Vec::new();
        };
        // Each stat is a Frame (LureSpeed, Luck, ...) holding a `Label`; older layouts had the labels directly.
        let mut labels = Vec::new();
        for (child, name) in self.named_children(list) {
            if self.game.visible(child) == Some(false) {
                continue;
            }
            if name == "Label" {
                labels.push(child);
            } else if let Some(label) = self.game.child_named(child, "Label").filter(|&label| self.game.visible(label) != Some(false)) {
                labels.push(label);
            }
        }
        labels.into_iter().filter_map(|label| split_stat(&rod::normalize_rod_text(&self.game.text(label)))).collect()
    }

    pub fn reel_extras(&mut self) -> ReelExtras {
        let non_empty = |text: String| (!text.is_empty()).then_some(text);
        let icon = self.spot(FISH).and_then(|fish| self.game.child_named(fish, "icon")).and_then(|icon| non_empty(self.game.image(icon)));
        let speed = self.spot(TRACK).and_then(|track| self.game.child_named(track, "progressspeed"));
        ReelExtras { icon, progress_speed: speed.and_then(|label| non_empty(self.game.text(label))) }
    }

    pub fn catch_announcements(&mut self) -> Vec<Announcement> {
        let Some(list) = self.spot(ANNOUNCEMENTS) else {
            return Vec::new();
        };
        let frames = self.named_children(list).into_iter().filter(|(_, name)| name == "catch");
        let shown = frames.filter_map(|(frame, _)| Some(Announcement { id: frame, text: self.game.text(self.game.child_named(frame, "Main")?) }));
        shown.filter(|announcement| catchinfo::is_catch_message(&announcement.text)).collect()
    }

    pub fn special_traits(&mut self) -> Vec<String> {
        let Some(container) = self.spot(REEL).and_then(|reel| self.game.child_named(reel, "SpecialContainer")) else {
            return Vec::new();
        };
        trait_names(self.game.children(container).into_iter().map(|child| (self.game.class(child), self.game.name(child))))
    }

    /// Every instance below `root`, level by level, up to the search limit.
    /// Once the limit is reached no further child list is read, so one search costs at most `SEARCH_MAX` of them.
    fn descendants(&self, root: usize) -> Vec<usize> {
        let mut found = self.game.children(root);
        found.truncate(SEARCH_MAX);
        let mut next = 0;
        while next < found.len() && found.len() < SEARCH_MAX {
            let room = SEARCH_MAX - found.len();
            let children = self.game.children(found[next]);
            found.extend(children.into_iter().take(room));
            next += 1;
        }
        found
    }

    /// One card of the Fish Food list: a frame with a `Buy` button that has a `Label` text. The card's `FoodName`
    /// and `Amount` texts are read when it has them. A card or button that reads as hidden is left out.
    /// The button's rectangle is the one in memory, which is stale while the card is outside the list.
    fn food_card(&self, card: usize) -> Option<FoodCard> {
        let button = self.game.child_named(card, "Buy")?;
        let hidden = self.game.visible(card) == Some(false) || self.game.visible(button) == Some(false);
        if hidden || !BUTTON_CLASSES.contains(&self.game.class(button).as_str()) {
            return None;
        }
        let text = |above: usize, name: &str| self.game.child_named(above, name).map(|label| self.game.text(label).trim().to_string());
        Some(FoodCard {
            name: text(card, "FoodName").unwrap_or_default(),
            label: text(button, "Label")?,
            button: self.game.abs_rect(button)?,
            amount: text(card, "Amount"),
        })
    }

    /// One dump line per instance below `instance`, depth first, until the depth or the line limit is reached.
    fn dump_below(&self, instance: usize, depth: usize, lines: &mut Vec<String>) {
        self.dump_below_within(instance, depth, (DUMP_DEPTH, DUMP_LINES, false), lines);
    }

    /// `dump_below` with its limits given: the deepest level, the most lines, and whether image ids are written.
    fn dump_below_within(&self, instance: usize, depth: usize, limits: (usize, usize, bool), lines: &mut Vec<String>) {
        let (deepest, most_lines, images) = limits;
        if depth > deepest {
            return;
        }
        for child in self.game.children(instance) {
            if lines.len() >= most_lines {
                return;
            }
            lines.push(self.dump_line_with(child, depth, images));
            self.dump_below_within(child, depth + 1, limits, lines);
        }
    }

    fn dump_line(&self, instance: usize, depth: usize) -> String {
        self.dump_line_with(instance, depth, false)
    }

    fn dump_line_with(&self, instance: usize, depth: usize, images: bool) -> String {
        let class = self.game.class(instance);
        let visible = self.game.visible(instance).map_or_else(|| "?".to_string(), |visible| visible.to_string());
        let rect = self.game.abs_rect(instance).map_or_else(|| "none".to_string(), |r| format!("{},{} {}x{}", r.x, r.y, r.w, r.h));
        let mut line = format!("{}{} [{class}] visible={visible} rect={rect}", "  ".repeat(depth), self.game.name(instance));
        if class == "TextLabel" || class == "TextButton" {
            line.push_str(&format!(" text={:?}", self.game.text(instance)));
        }
        if images && (class == "ImageLabel" || class == "ImageButton") {
            line.push_str(&format!(" image={:?}", self.game.image(instance)));
        }
        line
    }

    /// The local player's name, the text a dump must not hold.
    fn player_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.game.local_player().map(|player| self.game.name(player)).into_iter().collect();
        names.retain(|name| !name.trim().is_empty() && name != UNREADABLE_NAME);
        names
    }

    /// The area a "Claim" text covers: the button it is, or the nearest button above it, else the text itself.
    /// Only a text that reads as hidden is left out. One whose visibility cannot be read counts.
    fn claim_zone(&self, instance: usize, window: usize) -> Option<Rect> {
        let class = self.game.class(instance);
        let is_text = class == "TextButton" || class == "TextLabel";
        if !is_text || self.game.visible(instance) == Some(false) {
            return None;
        }
        if !self.game.text(instance).to_lowercase().contains(CLAIM_TEXT) {
            return None;
        }
        let button = if class == "TextLabel" { self.button_above(instance, window) } else { None };
        button.and_then(|button| self.game.abs_rect(button)).or_else(|| self.game.abs_rect(instance))
    }

    /// The nearest ancestor of `label` that is a button, looked for below `window` only.
    fn button_above(&self, label: usize, window: usize) -> Option<usize> {
        let mut current = label;
        for _ in 0..CLAIM_BUTTON_DEPTH {
            current = self.game.parent(current).filter(|&parent| parent != window)?;
            if BUTTON_CLASSES.contains(&self.game.class(current).as_str()) {
                return Some(current);
            }
        }
        None
    }
}

impl FishingGame for MemoryGame {
    fn check_session(&mut self) -> Result<(), ReadFault> {
        self.tick_root = None;
        let process = &self.game.process;
        process.read_u8(process.base).ok_or(ReadFault::Gone("Roblox"))?;
        self.tick_root = Some(self.session.checked_player_gui(&self.game)?);
        Ok(())
    }

    fn power_percent(&mut self) -> Result<PowerRead, ReadFault> {
        let Some(character) = self.session.character(&self.game) else {
            self.power_bar = 0;
            return Ok(PowerRead::Unknown);
        };
        if !self.power_bar_is_good(character) {
            self.power_bar = self.find_power_bar(character).unwrap_or(0);
        }
        if self.power_bar == 0 {
            return Ok(PowerRead::NoBar);
        }
        let size = self.game.udim2(self.power_bar, "Size").ok_or(ReadFault::Unreadable("the power bar"))?;
        if !(-POWER_SCALE_SLACK..=1.0 + POWER_SCALE_SLACK).contains(&size.y_scale) {
            return Err(ReadFault::BadValue("the power bar"));
        }
        Ok(PowerRead::Percent(size.y_scale.clamp(0.0, 1.0) * 100.0))
    }

    fn forget_power_bar(&mut self) {
        self.power_bar = 0;
    }

    fn reel(&mut self) -> Result<ReelState, ReadFault> {
        let absent = ReelState { gui_visible: false, bars: None, progress_percent: None };
        let Some(reel) = self.spot(REEL) else {
            return Ok(absent);
        };
        if !self.game.enabled(reel).ok_or(ReadFault::Unreadable("the reel GUI"))? {
            return Ok(absent);
        }
        Ok(ReelState { gui_visible: true, bars: self.bars(reel)?, progress_percent: self.progress()? })
    }

    fn shake_button(&mut self) -> Result<Option<ShakeButton>, ReadFault> {
        let enabled = self.spot(SHAKE_GUI).is_some_and(|gui| self.game.enabled(gui) == Some(true));
        if !enabled {
            return Ok(None);
        }
        let Some(button) = self.spot(SHAKE_BUTTON).filter(|&button| self.game.visible(button) == Some(true)) else {
            return Ok(None);
        };
        let rect = self.game.abs_rect(button).ok_or(ReadFault::BadValue("the shake button"))?;
        let viewport = self.game.viewport_size().ok_or(ReadFault::Unreadable("the viewport"))?;
        Ok(Some(ShakeButton { rect, viewport }))
    }

    fn is_tool_equipped(&mut self) -> Option<bool> {
        match self.hand() {
            Hand::Unknown => None,
            Hand::Empty => Some(false),
            Hand::Tool { .. } => Some(true),
        }
    }

    fn is_rod_equipped(&mut self) -> Option<bool> {
        match self.hand() {
            Hand::Unknown => None,
            Hand::Empty => Some(false),
            Hand::Tool { instance, name } => {
                let named_by_slot = self.rod_slot_text().is_some_and(|slot| rod::tool_matches_slot(&name, &slot));
                Some(named_by_slot || self.has_rod_structure(instance))
            }
        }
    }
}

impl crate::totem::TotemGame for MemoryGame {
    fn held_tool(&mut self) -> Option<String> {
        match self.hand() {
            Hand::Tool { name, .. } => Some(name),
            Hand::Empty => Some(String::new()),
            Hand::Unknown => None,
        }
    }

    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
        self.hotbar_slots()
    }

    fn inventory_open(&mut self) -> bool {
        crate::enchant::EnchantGame::inventory_open(self)
    }

    fn inventory_tile(&mut self, name: &str) -> Option<Rect> {
        let inventory = self.gui(&INVENTORY)?;
        let container = self.game.child_named(inventory, "itemContainer")?;
        let shown = self.game.abs_rect(container)?;
        self.game.children(container).into_iter().find_map(|tile| {
            let label = self.game.child_named(tile, "ItemName")?;
            if !self.game.text(label).trim().eq_ignore_ascii_case(name.trim()) || self.game.visible(tile) != Some(true) {
                return None;
            }
            let rect = self.game.abs_rect(tile)?;
            // A tile scrolled out of the window is not clicked.
            let inside = rect.y >= shown.y - 1.0 && rect.y + rect.h <= shown.y + shown.h + 1.0;
            inside.then_some(rect)
        })
    }

    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }
}

impl crate::invsearch::SearchGame for MemoryGame {
    fn search_box(&mut self) -> Option<Rect> {
        if !crate::enchant::EnchantGame::inventory_open(self) {
            return None;
        }
        let box_ = self.search_textbox()?;
        let rect = self.game.abs_rect(box_)?;
        let (width, height) = self.game.viewport_size()?;
        // Only a box that shows in full is clicked.
        let whole = rect.x >= 0.0 && rect.y >= 0.0 && rect.x + rect.w <= width && rect.y + rect.h <= height && rect.w >= 20.0 && rect.h >= 8.0;
        whole.then_some(rect)
    }

    fn search_text(&mut self) -> Option<String> {
        let box_ = self.search_textbox()?;
        self.game.textbox_state(box_).map(|(text, _)| text)
    }

    fn search_focused(&mut self) -> Option<bool> {
        let box_ = self.search_textbox()?;
        self.game.textbox_state(box_).map(|(_, cursor)| cursor >= 1)
    }

    fn search_cursor(&mut self) -> Option<i32> {
        let box_ = self.search_textbox()?;
        self.game.textbox_state(box_).map(|(_, cursor)| cursor)
    }

    fn blur_spot(&mut self) -> Option<Rect> {
        // "39,869 Items • 9,769 Stacks": a TextLabel, so a click on it only takes the focus off the box.
        let inventory = self.gui(&INVENTORY)?;
        let label = self.walk(inventory, &["Topbar", "Label"])?;
        if self.game.visible(label) != Some(true) {
            return None;
        }
        self.game.abs_rect(label).filter(|rect| rect.w >= 20.0 && rect.h >= 8.0)
    }

    fn shown_items(&mut self) -> Vec<String> {
        let Some(container) = self.gui(&INVENTORY).and_then(|inventory| self.game.child_named(inventory, "itemContainer")) else {
            return Vec::new();
        };
        let Some(shown) = self.game.abs_rect(container) else {
            return Vec::new();
        };
        self.game
            .children(container)
            .into_iter()
            .filter(|&tile| self.game.visible(tile) == Some(true))
            .filter(|&tile| self.game.abs_rect(tile).is_some_and(|rect| rect.y + rect.h > shown.y && rect.y < shown.y + shown.h))
            .filter_map(|tile| self.game.child_named(tile, "ItemName").map(|label| self.game.text(label)))
            .collect()
    }

    fn close_button(&mut self) -> Option<Rect> {
        let inventory = self.gui(&INVENTORY)?;
        let button = self.walk(inventory, &["TopButtons", "Close"])?;
        self.game.abs_rect(button)
    }
}

impl MemoryGame {
    /// The Equipment Bag's rod search box, `equipment.Header.IgnoreList.Search.TextBox`.
    fn rod_search_textbox(&mut self) -> Option<usize> {
        let window = self.gui(&EQUIPMENT_WINDOW)?;
        self.walk(window, &["Header", "IgnoreList", "Search", "TextBox"])
    }

    /// The inventory's search box, `inventory.Topbar.Search.TextBox`.
    fn search_textbox(&mut self) -> Option<usize> {
        let inventory = self.gui(&INVENTORY)?;
        self.walk(inventory, &["Topbar", "Search", "TextBox"])
    }
}

impl crate::enchant::EnchantGame for MemoryGame {
    fn carried_tools(&mut self) -> Vec<String> {
        let bag = self.game.local_player().and_then(|player| self.game.child_named(player, "Backpack"));
        let mut tools: Vec<String> = bag.map(|bag| self.named_children(bag)).unwrap_or_default().into_iter().map(|(_, name)| name).collect();
        tools.extend(crate::totem::TotemGame::held_tool(self));
        tools.retain(|name| name != UNREADABLE_NAME);
        tools
    }

    fn held_tool(&mut self) -> Option<String> {
        crate::totem::TotemGame::held_tool(self)
    }

    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
        self.hotbar_slots()
    }

    fn equipped_enchants(&mut self) -> Option<Vec<String>> {
        let cards = self.gui(&ROD_CARDS)?;
        let equipped = self.named_children(cards).into_iter().find(|&(card, _)| {
            let label = self.game.child_named(card, "Equip").and_then(|button| self.game.child_named(button, "Label"));
            label.is_some_and(|label| self.game.text(label).trim() == EQUIPPED_LABEL)
        })?;
        Some(self.rod_enchants(&equipped.1).into_iter().map(|enchant| enchant.name).collect())
    }

    fn inventory_open(&mut self) -> bool {
        self.gui(&INVENTORY).is_some_and(|inventory| self.game.visible(inventory) == Some(true))
    }

    fn enchant_button(&mut self) -> Option<Rect> {
        if !crate::enchant::EnchantGame::inventory_open(self) {
            return None;
        }
        let button = self.gui(&INVENTORY).and_then(|inventory| self.walk(inventory, &["TopButtons", "Enchant"]))?;
        self.game.abs_rect(button)
    }

    fn confirm_button(&mut self) -> Option<Rect> {
        let question = self.gui(&INVENTORY).and_then(|inventory| self.game.child_named(inventory, "Confirmation"))?;
        if self.game.visible(question) != Some(true) {
            return None;
        }
        // The same window asks other questions; this one is about enchanting.
        let title = self.game.child_named(question, "Title").map(|title| self.game.text(title)).unwrap_or_default();
        if !title.to_lowercase().contains("enchant") {
            return None;
        }
        let confirm = self.game.child_named(question, "Confirm")?;
        self.game.abs_rect(confirm)
    }

    fn keepers_button(&mut self) -> Option<Rect> {
        let prompt = self.gui(&KEEPERS_PROMPT)?;
        if self.game.visible(prompt) != Some(true) {
            return None;
        }
        let body = self.game.child_named(prompt, "Body").map(|body| self.game.text(body)).unwrap_or_default();
        if !body.to_lowercase().contains("enchant your") {
            return None;
        }
        let options = self.game.child_named(prompt, "Options")?;
        let button = self.game.children(options).into_iter().find(|&button| {
            self.game.child_named(button, "Label").is_some_and(|label| self.game.text(label).trim() == ENCHANT_ROD_LABEL)
        })?;
        self.game.abs_rect(button)
    }

    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }
}

impl crate::recharge::RechargeGame for MemoryGame {
    fn rod_power(&mut self) -> Option<f32> {
        let label = self.gui(&HOTBAR).and_then(|hotbar| self.walk(hotbar, &POWER_LABEL))?;
        if self.game.visible(label) != Some(true) {
            return None;
        }
        crate::recharge::parse_power(&self.game.text(label))
    }

    fn relic_tile(&mut self) -> Option<Rect> {
        if !crate::enchant::EnchantGame::inventory_open(self) {
            return None;
        }
        let inventory = self.gui(&INVENTORY)?;
        let container = self.game.child_named(inventory, "itemContainer")?;
        // Tiles scrolled out of the window keep a position; a tile is clicked in the part of it the window shows,
        // which for the grid's first and last rows is only part of the tile (the rows sit half outside).
        let shown = self.game.abs_rect(container)?;
        let inside = |rect: Rect| -> Option<Rect> {
            let top = rect.y.max(shown.y);
            let bottom = (rect.y + rect.h).min(shown.y + shown.h);
            let left = rect.x.max(shown.x);
            let right = (rect.x + rect.w).min(shown.x + shown.w);
            (bottom - top >= MIN_TILE_SHOWN && right - left >= MIN_TILE_SHOWN).then_some(Rect { x: left, y: top, w: right - left, h: bottom - top })
        };
        let mut tiles: Vec<Rect> = self
            .game
            .children(container)
            .into_iter()
            .filter(|&tile| self.game.visible(tile) == Some(true))
            .filter(|&tile| {
                let name = self.game.child_named(tile, "ItemName").map(|label| self.game.text(label)).unwrap_or_default();
                crate::recharge::is_plain_relic(&name)
            })
            .filter_map(|tile| self.game.abs_rect(tile))
            .filter_map(inside)
            .collect();
        // The tile the window shows most of first, so the click has room.
        tiles.sort_by(|a, b| b.h.total_cmp(&a.h).then(a.y.total_cmp(&b.y)).then(a.x.total_cmp(&b.x)));
        tiles.into_iter().next()
    }

    fn altar_busy_okay(&mut self) -> Option<Rect> {
        let question = self.gui(&INVENTORY).and_then(|inventory| self.game.child_named(inventory, "Confirmation"))?;
        if self.game.visible(question) != Some(true) {
            return None;
        }
        let title = self.game.child_named(question, "Title").map(|title| self.game.text(title)).unwrap_or_default();
        if !title.to_lowercase().contains("recharging") {
            return None;
        }
        let okay = self.game.child_named(question, "Confirm")?;
        (self.game.visible(okay) == Some(true)).then(|| self.game.abs_rect(okay)).flatten()
    }

    fn inventory_scroll(&mut self) -> Option<(f32, f32)> {
        if !crate::enchant::EnchantGame::inventory_open(self) {
            return None;
        }
        let inventory = self.gui(&INVENTORY)?;
        let frame = self.game.child_named(inventory, "scroll")?;
        let shown = self.game.abs_rect(frame)?;
        let (top, bottom) = self.game.scroll_canvas(frame)?;
        let position = shown.y - top;
        let max = (bottom - top) - shown.h;
        (position >= -2.0 && position <= max + 2.0).then_some((position.max(0.0), max.max(0.0)))
    }

    fn inventory_grid(&mut self) -> Option<Rect> {
        if !crate::enchant::EnchantGame::inventory_open(self) {
            return None;
        }
        let inventory = self.gui(&INVENTORY)?;
        let container = self.game.child_named(inventory, "itemContainer")?;
        self.game.abs_rect(container).filter(|rect| rect.w >= 20.0 && rect.h >= 20.0)
    }
}

impl MemoryGame {
    /// The rod swapper's light read of the rod cards: the owned rods, and the one whose card's Equip Label says
    /// "[Equipped]". It reads only each card's name and its Equip > Label text, never the whole card.
    pub fn rod_cards_light(&mut self) -> Option<(Vec<String>, Option<String>)> {
        let cards = self.gui(&ROD_CARDS)?;
        let mut owned = Vec::new();
        let mut equipped = None;
        for (card, name) in self.named_children(cards) {
            if name.is_empty() || name == UNREADABLE_NAME || self.game.class(card) != "Frame" {
                continue;
            }
            let label = self.game.child_named(card, "Equip").and_then(|button| self.game.child_named(button, "Label"));
            if equipped.is_none() && label.is_some_and(|label| self.game.text(label).trim() == EQUIPPED_LABEL) {
                equipped = Some(name.clone());
            }
            owned.push(name);
        }
        Some((owned, equipped))
    }
}

/// The Equipment Bag's window, which shows while the bag is held.
const EQUIPMENT_WINDOW: [&str; 3] = ["hud", "safezone", "equipment"];

impl crate::rodswap::RodSwapGame for MemoryGame {
    fn held_tool(&mut self) -> Option<String> {
        crate::totem::TotemGame::held_tool(self)
    }

    fn hotbar(&mut self) -> Option<Vec<(Option<f32>, String)>> {
        self.hotbar_slots()
    }

    fn rod_in_hand(&mut self) -> Option<bool> {
        FishingGame::is_rod_equipped(self)
    }

    fn equipment_open(&mut self) -> bool {
        self.gui(&EQUIPMENT_WINDOW).is_some_and(|window| self.game.visible(window) == Some(true))
    }

    fn rod_search_box(&mut self) -> Option<Rect> {
        if !crate::rodswap::RodSwapGame::equipment_open(self) {
            return None;
        }
        let box_ = self.rod_search_textbox()?;
        if self.game.visible(box_) == Some(false) {
            return None;
        }
        let rect = self.game.abs_rect(box_)?;
        let (width, height) = self.game.viewport_size()?;
        // Only a box that shows in full is clicked.
        let whole = rect.x >= 0.0 && rect.y >= 0.0 && rect.x + rect.w <= width && rect.y + rect.h <= height && rect.w >= 20.0 && rect.h >= 8.0;
        whole.then_some(rect)
    }

    fn rod_search_text(&mut self) -> Option<String> {
        let box_ = self.rod_search_textbox()?;
        self.game.textbox_state(box_).map(|(text, _)| text)
    }

    fn rod_search_focused(&mut self) -> Option<bool> {
        let box_ = self.rod_search_textbox()?;
        self.game.textbox_state(box_).map(|(_, cursor)| cursor >= 1)
    }

    fn rod_search_cursor(&mut self) -> Option<i32> {
        let box_ = self.rod_search_textbox()?;
        self.game.textbox_state(box_).map(|(_, cursor)| cursor)
    }

    /// The card row, only while every frame from the window down to it shows, so a hidden Rods page is never
    /// taken for a shown one.
    fn rod_list(&mut self) -> Option<Rect> {
        if !crate::rodswap::RodSwapGame::equipment_open(self) {
            return None;
        }
        let root = self.root()?;
        let mut current = root;
        for name in ROD_CARDS {
            current = self.game.child_named(current, name)?;
            if self.game.visible(current) == Some(false) {
                return None;
            }
        }
        self.game.abs_rect(current)
    }

    /// The card named `rod` (letter case aside). Its button is clickable only when the Equip control is a
    /// TextButton or ImageButton whose Label reads exactly "[Equip]".
    fn rod_card(&mut self, rod: &str) -> Option<crate::rodswap::RodCard> {
        if !crate::rodswap::RodSwapGame::equipment_open(self) {
            return None;
        }
        let cards = self.gui(&ROD_CARDS)?;
        let rod = rod.trim();
        let card = self.named_children(cards).into_iter().find(|(card, name)| name.trim().eq_ignore_ascii_case(rod) && self.game.class(*card) == "Frame")?.0;
        let button = self.game.child_named(card, "Equip")?;
        if self.game.visible(card) == Some(false) || self.game.visible(button) == Some(false) {
            return None;
        }
        let label = self.game.child_named(button, "Label").map(|label| self.game.text(label));
        let label = label.as_deref().map(str::trim);
        let is_button = BUTTON_CLASSES.contains(&self.game.class(button).as_str());
        let rect = self.game.abs_rect(button)?;
        Some(crate::rodswap::RodCard {
            button: rect,
            equipped: label == Some(EQUIPPED_LABEL),
            clickable: is_button && label == Some(crate::rodswap::EQUIP_LABEL),
        })
    }

    fn rod_names(&mut self) -> Vec<String> {
        if !crate::rodswap::RodSwapGame::equipment_open(self) {
            return Vec::new();
        }
        let Some(cards) = self.gui(&ROD_CARDS) else { return Vec::new() };
        let mut shown: Vec<(f32, String)> = self
            .named_children(cards)
            .into_iter()
            .filter(|(card, name)| !name.is_empty() && name != UNREADABLE_NAME && self.game.class(*card) == "Frame")
            .filter_map(|(card, name)| self.game.abs_rect(card).map(|rect| (rect.x, name)))
            .collect();
        shown.sort_by(|a, b| a.0.total_cmp(&b.0));
        shown.into_iter().map(|(_, name)| name).collect()
    }

    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }
}

impl AquariumGame for MemoryGame {
    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }

    fn open_button(&mut self) -> Option<Rect> {
        let button = self.gui(&AQUARIUM_BUTTON)?;
        self.game.abs_rect(button)
    }

    /// The window reads as visible, and nothing above it reads as hidden or switched off.
    fn window_open(&mut self) -> bool {
        let Some(window) = self.gui(&AQUARIUM_WINDOW) else {
            return false;
        };
        let hud_off = self.gui(&AQUARIUM_WINDOW[..1]).is_some_and(|hud| self.game.enabled(hud) == Some(false));
        let zone_hidden = self.gui(&AQUARIUM_WINDOW[..2]).is_some_and(|zone| self.game.visible(zone) == Some(false));
        self.game.visible(window) == Some(true) && !hud_off && !zone_hidden
    }

    fn close_button(&mut self) -> Option<Rect> {
        let close = self.gui(&AQUARIUM_WINDOW).and_then(|window| self.game.child_named(window, "Close"))?;
        self.game.abs_rect(close)
    }

    fn food_list(&mut self) -> Option<Rect> {
        let row = self.gui(&FOOD_ROW)?;
        let clipper = self.game.child_of_class(row, "ScrollingFrame")?;
        self.game.abs_rect(clipper)
    }

    fn food_cards(&mut self) -> Vec<FoodCard> {
        let Some(scroller) = self.gui(&FOOD_ROW).and_then(|row| self.game.child_of_class(row, "ScrollingFrame")) else {
            return Vec::new();
        };
        let mut cards: Vec<FoodCard> = self.game.children(scroller).into_iter().filter_map(|card| self.food_card(card)).collect();
        cards.sort_by(|a, b| a.button.x.total_cmp(&b.button.x));
        cards
    }

    fn claim_zones(&mut self) -> Vec<Rect> {
        let Some(window) = self.gui(&AQUARIUM_WINDOW) else {
            return Vec::new();
        };
        self.descendants(window).into_iter().filter_map(|instance| self.claim_zone(instance, window)).collect()
    }

    fn window_dump(&mut self) -> Option<String> {
        let window = self.gui(&AQUARIUM_WINDOW)?;
        let mut lines = vec![self.dump_line(window, 0)];
        self.dump_below(window, 1, &mut lines);
        let truncated = lines.len() >= DUMP_LINES;
        let mut text = lines.join("\n");
        if truncated {
            text.push_str("\n(cut at the line limit)");
        }
        Some(without_names(&text, &self.player_names()))
    }
}

impl MemoryGame {
    /// The reel GUI as text for a bug report: PlayerGui.reel and everything below it, with names, classes,
    /// visibility, rectangles, texts and image ids, the player's name left out. `None` when the GUI is not there.
    /// It costs a few milliseconds of reads, so it is taken only now and then.
    pub fn reel_snapshot(&mut self) -> Option<String> {
        let reel = self.gui(&["reel"])?;
        let mut lines = vec![self.dump_line_with(reel, 0, true)];
        self.dump_below_within(reel, 1, (REEL_SNAPSHOT_DEPTH, REEL_SNAPSHOT_LINES, true), &mut lines);
        let truncated = lines.len() >= REEL_SNAPSHOT_LINES;
        let mut text = lines.join("\n");
        if truncated {
            text.push_str("\n(cut at the line limit)");
        }
        text.push('\n');
        Some(without_names(&text, &self.player_names()))
    }
}

/// The Appraiser NPC in Moosewood and the parts the appraise run reads.
const APPRAISER: [&str; 3] = ["world", "npcs", "Appraiser"];
/// The NPC dialog's options billboard under PlayerGui, and the frame that holds its rows.
const OPTIONS_BILLBOARD: &str = "options";
const OPTIONS_SAFEZONE: &str = "safezone";
/// Where the options BillboardGui keeps the world point of its top-left corner, three floats. Not in the offsets
/// feeds: found by hand on build version-c1f9d027352b4852, where it projected to the billboard's top-left pixel
/// as measured on the screen (972.6, 415.3 against 973, 416). A point that is not near the Appraiser is not used.
const OPTIONS_CORNER_OFFSET: usize = 0x5d8;
/// The corner is trusted only this close to the Appraiser's head, in studs.
const OPTIONS_CORNER_MAX_STUDS: f32 = 25.0;
/// Most rows read from the dialog.
const OPTIONS_MAX: usize = 12;

impl MemoryGame {
    fn appraiser(&self) -> Option<usize> {
        let workspace = self.game.resolve("Workspace")?;
        self.walk(workspace, &APPRAISER)
    }

    /// The options billboard's top-left corner in viewport pixels, from its world point and the camera.
    fn options_corner(&self, billboard: usize) -> Option<(f32, f32)> {
        let mut floats = [0f32; 3];
        for (index, value) in floats.iter_mut().enumerate() {
            *value = self.game.process.read_f32(billboard.wrapping_add(OPTIONS_CORNER_OFFSET + index * 4))?;
        }
        if !floats.iter().all(|value| value.is_finite()) {
            return None;
        }
        let head = self.appraiser().and_then(|npc| self.game.child_named(npc, "Head")).and_then(|head| self.game.part_position(head))?;
        let distance = floats.iter().zip(head).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt();
        if distance > OPTIONS_CORNER_MAX_STUDS {
            log::debug!("Auto appraise: the options corner reads {floats:?}, {distance:.0} studs from the Appraiser, so it is not used");
            return None;
        }
        let matrix = self.game.view_matrix()?;
        let viewport = self.game.viewport_size()?;
        crate::harpoon::project::project(&matrix, floats, viewport)
    }

    /// The texts of the info billboard over the held fish, `Character.fishinfo`. Its `Author` label holds a
    /// player's name and is never read.
    fn fish_info(&mut self) -> Option<crate::appraise::FishInfo> {
        let character = self.session.character(&self.game)?;
        let billboard = self.game.child_named(character, "fishinfo")?;
        let info = self.game.child_named(billboard, "Info")?;
        let text = |parent: usize, name: &str| self.game.child_named(parent, name).map(|label| self.game.text(label));
        let weight = text(billboard, "Weight").or_else(|| text(info, "Weight")).unwrap_or_default();
        Some(crate::appraise::FishInfo { name: text(info, "_Name")?, subvalues: text(info, "Subvalues").unwrap_or_default(), weight })
    }
}

impl crate::appraise::AppraiseGame for MemoryGame {
    /// The tool in hand, with its mutation, weight, Shiny and Sparkling from the fish's info billboard when that
    /// billboard names the same fish.
    fn held_fish(&mut self) -> Option<Option<crate::appraise::HeldFish>> {
        match self.hand() {
            Hand::Unknown => None,
            Hand::Empty => Some(None),
            Hand::Tool { name, .. } => {
                let info = self.fish_info();
                Some(Some(crate::appraise::held_fish(&name, info.as_ref())))
            }
        }
    }

    fn appraiser_distance(&mut self) -> Option<f32> {
        let character = self.session.character(&self.game)?;
        let player = self.game.child_named(character, "HumanoidRootPart").and_then(|part| self.game.part_position(part))?;
        let npc = self.appraiser().and_then(|npc| self.game.child_named(npc, "HumanoidRootPart")).and_then(|part| self.game.part_position(part))?;
        let distance = player.iter().zip(npc).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt();
        distance.is_finite().then_some(distance)
    }

    fn speech(&mut self) -> Option<String> {
        let npc = self.appraiser()?;
        let title = self.walk(npc, &["Head", "dialogline", "title"])?;
        Some(self.game.text(title).trim().to_string())
    }

    fn options(&mut self) -> Vec<crate::appraise::DialogOption> {
        let Some(billboard) = self.gui(&[OPTIONS_BILLBOARD]) else {
            return Vec::new();
        };
        let Some(safezone) = self.game.child_named(billboard, OPTIONS_SAFEZONE) else {
            return Vec::new();
        };
        if self.game.visible(safezone) != Some(true) {
            return Vec::new();
        }
        // Rows are frames called "1option", "2option" and so on; the hidden "template" is not one.
        let mut rows: Vec<(u32, usize)> = self
            .game
            .children(safezone)
            .into_iter()
            .filter_map(|child| {
                let name = self.game.name(child);
                let number = name.strip_suffix("option")?.parse::<u32>().ok()?;
                (self.game.class(child) == "Frame" && self.game.visible(child) == Some(true)).then_some((number, child))
            })
            .take(OPTIONS_MAX)
            .collect();
        rows.sort_by_key(|&(number, _)| number);
        let corner = if rows.is_empty() { None } else { self.options_corner(billboard) };
        rows.into_iter()
            .filter_map(|(_, row)| {
                let label = self.game.child_named(row, "text")?;
                let text = crate::appraise::option_text(&self.game.text(label));
                // The rows' rectangles are in the billboard's own pixels, which are screen pixels from its corner.
                let rect = corner.zip(self.game.abs_rect(label)).map(|((x, y), rect)| Rect { x: rect.x + x, y: rect.y + y, w: rect.w, h: rect.h });
                Some(crate::appraise::DialogOption { text, rect })
            })
            .collect()
    }

    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }

    fn result_texts(&mut self) -> Vec<String> {
        let Some(root) = self.root() else {
            return Vec::new();
        };
        let names = self.player_names();
        let mutations: Vec<String> = crate::appraise::MUTATIONS.iter().map(|name| name.to_lowercase()).collect();
        let mut found = Vec::new();
        let mut queue = std::collections::VecDeque::from([(root, String::from("PlayerGui"))]);
        let mut visited = 0;
        while let Some((instance, path)) = queue.pop_front() {
            if visited == RESULT_SCAN_MAX || found.len() == RESULT_TEXTS_MAX {
                break;
            }
            visited += 1;
            for child in self.game.children(instance) {
                let name = self.game.name(child);
                // A label that holds a player's name is never read.
                if name == "Author" {
                    continue;
                }
                let class = self.game.class(child);
                let hidden = if class == "ScreenGui" { self.game.enabled(child) == Some(false) } else { self.game.visible(child) == Some(false) };
                if hidden {
                    continue;
                }
                let child_path = format!("{path}.{name}");
                if class.starts_with("Text") {
                    let text = self.game.text(child);
                    let lower = text.to_lowercase();
                    let mentions = lower.contains("kg") || mutations.iter().any(|mutation| lower.contains(mutation.as_str()));
                    if mentions && text.len() <= RESULT_TEXT_LEN_MAX {
                        found.push(without_names(&format!("{child_path}: {text}"), &names));
                    }
                }
                queue.push_back((child, child_path));
            }
        }
        found
    }
}

/// The most instances one result-popup scan visits, the most texts it returns and the longest text it keeps.
const RESULT_SCAN_MAX: usize = 6000;
const RESULT_TEXTS_MAX: usize = 400;
const RESULT_TEXT_LEN_MAX: usize = 200;

impl crate::nuke::NukeGame for MemoryGame {
    /// Cheap enough for every tick: the needle's address is remembered, and only the gauge's rectangle is read
    /// while the minigame is not up.
    fn nuke_minigame(&mut self) -> Option<crate::nuke::NukeState> {
        let pointer = self.spot(NUKE_POINTER)?;
        let marker = self.game.parent(pointer)?;
        let rect = self.game.abs_rect(marker)?;
        let (width, height) = self.game.viewport_size()?;
        let on_screen = rect.x < width && rect.y < height && rect.x + rect.w > 0.0 && rect.y + rect.h > 0.0;
        if !on_screen {
            return None;
        }
        let process = &self.game.process;
        let rotation = process.read_f32(pointer.wrapping_add(ROTATION_OFFSET));
        let mut cache = [0.0f32; 3];
        let cache_read = cache.iter_mut().enumerate().all(|(index, value)| {
            process.read_f32(pointer.wrapping_add(ROTATION_CACHE_OFFSET + index * 4)).map(|read| *value = read).is_some()
        });
        let angle_deg = rotation.filter(|_| cache_read).and_then(|rotation| crate::nuke::checked_angle(rotation, cache));
        let finished = self.spot(NUKE_FINISHED).is_some_and(|label| self.game.visible(label) == Some(true));
        let seconds_left = self.spot(NUKE_SECONDS).and_then(|label| self.game.text(label).trim().parse().ok());
        Some(crate::nuke::NukeState { angle_deg, seconds_left, finished })
    }

    /// Read every tick only while a round is under way or its result is looked for. The label is read wherever
    /// Center is, on screen or slid away below it.
    fn nuke_signals(&mut self) -> Option<crate::nuke::EndSignals> {
        let finished = self.spot(NUKE_FINISHED)?;
        let center = self.game.parent(finished);
        let gui = center.and_then(|center| self.game.parent(center));
        let playing = |memory: &mut Self, spot: Spot| memory.spot(spot).and_then(|sound| memory.game.sound_playing(sound));
        let success_playing = playing(self, NUKE_SUCCESS);
        let fail_playing = playing(self, NUKE_FAIL);
        Some(crate::nuke::EndSignals {
            finished_visible: self.game.visible(finished),
            finished_transparency: self.game.text_transparency(finished),
            center_visible: center.and_then(|center| self.game.visible(center)),
            center_y: center.and_then(|center| self.game.sane_rect(center)).map(|rect| rect.y),
            gui_enabled: gui.and_then(|gui| self.game.enabled(gui)),
            success_playing,
            fail_playing,
        })
    }
}

impl HarpoonGame for MemoryGame {
    fn viewport(&mut self) -> Option<(f32, f32)> {
        self.game.viewport_size()
    }

    fn view_matrix(&mut self) -> Option<[f32; 16]> {
        self.game.view_matrix()
    }

    /// Every fish model in the rarity folders that has a `Hitbox` part at a readable place.
    fn roaming_fish(&mut self) -> Vec<RoamingFish> {
        let Some(root) = self.game.resolve(ROAMING_FISH) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let folders: Vec<(usize, String)> = self.game.children(root).into_iter().map(|folder| (folder, self.game.name(folder))).collect();
        for (fish, rarity) in folders.into_iter().flat_map(|(folder, rarity)| self.game.children(folder).into_iter().map(move |fish| (fish, rarity.clone()))) {
            let hitbox = self.game.child_named(fish, "Hitbox");
            let position = hitbox.and_then(|hitbox| self.game.part_position(hitbox)).filter(|position| position.iter().all(|value| value.is_finite()));
            if let Some(position) = position {
                found.push(RoamingFish { id: fish, name: self.game.name(fish), rarity, position });
            }
            if found.len() >= ROAMING_MAX {
                break;
            }
        }
        found
    }

    fn gun(&mut self) -> Gun {
        let held = match self.hand() {
            Hand::Unknown => return Gun::Unknown,
            // Any harpoon gun, named or not: its tool carries the game's harpoonClient script, as a rod carries rodClient.
            Hand::Tool { instance, name } => is_harpoon(&name) || self.has_harpoon_structure(instance),
            Hand::Empty => false,
        };
        if held {
            return Gun::Equipped;
        }
        match self.hotbar_slots() {
            None => Gun::Unknown,
            Some(slots) => harpoon_slot(&slots).map_or(Gun::Missing, Gun::InSlot),
        }
    }

    fn minigame_open(&mut self) -> bool {
        let Some(gui) = self.gui(&[MINIGAME]) else {
            return false;
        };
        let zone_hidden = self.game.child_named(gui, SAFEZONE).is_none_or(|zone| self.game.visible(zone) == Some(false));
        self.game.enabled(gui) == Some(true) && !zone_hidden
    }

    /// Only a direct child `pull` of the safezone that is shown. The templates below `buttonTemplates`, the
    /// `curse` and the `darkpull` are never looked at.
    fn pull(&mut self) -> Option<Pull> {
        if !self.minigame_open() {
            return None;
        }
        let zone = self.gui(&[MINIGAME, SAFEZONE])?;
        // After a hit the old button stays a moment, hidden, next to the new one: take the visible one.
        let button = self
            .game
            .children(zone)
            .into_iter()
            .rev()
            .find(|&child| self.game.name(child) == "pull" && self.game.visible(child) == Some(true))?;
        self.game.abs_rect(button).map(|rect| Pull { rect })
    }

    fn progress(&mut self) -> Option<f32> {
        let gui = self.gui(&[MINIGAME])?;
        let zone = self.game.child_named(gui, SAFEZONE);
        let track = self.game.child_named(gui, "progress").or_else(|| zone.and_then(|zone| self.game.child_named(zone, "progress")))?;
        let bar = self.game.child_named(track, "bar")?;
        let full = self.game.abs_rect(track)?.w;
        let width = self.raw_width(bar).filter(|width| (0.0..=PROGRESS_WIDTH_MAX).contains(width))?;
        Some((width / full).clamp(0.0, 1.0))
    }

    fn crosshair_color(&mut self) -> Option<[f32; 3]> {
        let dot = self.gui(&CROSSHAIR)?;
        self.game.color_at(dot, BACKGROUND_COLOR_OFFSET)
    }

    /// The character's HumanoidRootPart, where the player stands.
    fn player_position(&mut self) -> Option<[f32; 3]> {
        let character = self.session.character(&self.game)?;
        let root_part = self.game.child_named(character, "HumanoidRootPart")?;
        self.game.part_position(root_part).filter(|position| position.iter().all(|value| value.is_finite()))
    }
}

impl MemoryGame {
    /// The hotbar's slots as (left edge, item name), in the order the children are listed. None without a hotbar.
    fn hotbar_slots(&mut self) -> Option<Vec<(Option<f32>, String)>> {
        let hotbar = self.gui(&HOTBAR)?;
        let slots = self.game.children(hotbar).into_iter().filter(|&slot| self.game.class(slot) == "ImageButton" && self.game.name(slot) == "ItemTemplate");
        Some(
            slots
                .map(|slot| {
                    let text = self.game.child_named(slot, "ItemName").map(|label| self.game.text(label)).unwrap_or_default();
                    (self.game.abs_rect(slot).map(|rect| rect.x), text)
                })
                .collect(),
        )
    }
}

/// The Nuke minigame's parts in a fake game, for tests.
#[cfg(test)]
pub(crate) struct NukeParts {
    pub marker: usize,
    pub pointer: usize,
    pub finished: usize,
    pub center: usize,
    pub success: usize,
    pub fail: usize,
}

/// Where the gauge sits while the minigame is up, in the fake game's 1000 by 500 viewport.
#[cfg(test)]
pub(crate) const NUKE_ON_SCREEN: Rect = Rect { x: 400.0, y: 300.0, w: 200.0, h: 100.0 };

/// Adds the Nuke minigame as the game has it, hidden: the gauge has no size, the needle stands at 0.
#[cfg(test)]
pub(crate) fn add_nuke(tree: &mut crate::fakegame::Tree) -> NukeParts {
    let gui = tree.add(tree.player_gui, "ScreenGui", "NukeMinigame");
    let success = tree.add(gui, "Sound", "Success");
    let fail = tree.add(gui, "Sound", "Fail");
    let center = tree.add(gui, "Frame", "Center");
    let marker = tree.add(center, "ImageLabel", "Marker");
    tree.spec(marker).rect = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    let pointer = tree.add(marker, "ImageLabel", "Pointer");
    tree.spec(pointer).raw = vec![(ROTATION_OFFSET, 0.0), (ROTATION_CACHE_OFFSET, 0.0), (ROTATION_CACHE_OFFSET + 4, 0.0), (ROTATION_CACHE_OFFSET + 8, 1.0)];
    tree.add(center, "ImageButton", "Left");
    tree.add(center, "ImageButton", "Right");
    let seconds = tree.add(center, "TextLabel", "SecondTimer");
    tree.spec(seconds).text = "9".into();
    let finished = tree.add(center, "TextLabel", "Finished");
    tree.spec(finished).text = "Challenge completed!".into();
    tree.spec(finished).visible = false;
    NukeParts { marker, pointer, finished, center, success, fail }
}

/// Turns the needle to `angle` degrees, its render cache with it.
#[cfg(test)]
pub(crate) fn set_nuke_angle(baked: &crate::fakegame::Baked, pointer: usize, angle: f32) {
    let radians = angle.to_radians();
    baked.set_f32(pointer, ROTATION_OFFSET, angle);
    baked.set_f32(pointer, ROTATION_CACHE_OFFSET, angle);
    baked.set_f32(pointer, ROTATION_CACHE_OFFSET + 4, radians.sin());
    baked.set_f32(pointer, ROTATION_CACHE_OFFSET + 8, radians.cos());
}

/// A tool whose name ends with "Harpoon Gun" is the harpoon gun.
fn is_harpoon(name: &str) -> bool {
    name.trim().ends_with(HARPOON_SUFFIX)
}

/// The hotbar slot, counted from 1 at the left, of the first item that is the harpoon gun. Slots are put in
/// order by their left edge; a slot with no readable place goes last.
pub fn harpoon_slot(slots: &[(Option<f32>, String)]) -> Option<usize> {
    let mut order: Vec<&(Option<f32>, String)> = slots.iter().collect();
    order.sort_by(|a, b| a.0.unwrap_or(f32::INFINITY).total_cmp(&b.0.unwrap_or(f32::INFINITY)));
    order.iter().position(|(_, name)| is_harpoon(name)).map(|index| index + 1)
}

/// `text` with every one of `names` replaced by `PLAYER_MARK`, in any letter case.
pub fn without_names(text: &str, names: &[String]) -> String {
    let mut cleaned = text.to_string();
    for name in names.iter().filter(|name| !name.is_empty()) {
        let (lower_name, mut out, mut rest) = (name.to_lowercase(), String::new(), cleaned.as_str());
        while let Some(at) = rest.to_lowercase().find(&lower_name).filter(|&at| rest.is_char_boundary(at) && rest.is_char_boundary(at + name.len())) {
            out.push_str(&rest[..at]);
            out.push_str(PLAYER_MARK);
            rest = &rest[at + name.len()..];
        }
        out.push_str(rest);
        cleaned = out;
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakegame::Tree;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn pair(class: &str, name: &str) -> (String, String) {
        (class.to_string(), name.to_string())
    }

    #[test]
    fn a_stat_line_splits_at_the_first_colon_and_space() {
        assert_eq!(split_stat("Luck: 290%"), Some(("Luck".to_string(), "290%".to_string())));
        assert_eq!(split_stat("Progress Speed: +22% (+5.002%)"), Some(("Progress Speed".to_string(), "+22% (+5.002%)".to_string())));
        assert_eq!(split_stat("Caught: 6,846"), Some(("Caught".to_string(), "6,846".to_string())));
        assert_eq!(split_stat("no value"), None);
        assert_eq!(split_stat(": 5"), None);
    }

    #[test]
    fn enchant_name_drops_the_symbols_around_the_name() {
        assert_eq!(enchant_name(" \u{25C6} Sea King \u{2605} ").as_deref(), Some("Sea King"));
        assert_eq!(enchant_name("\u{2666} Cryogenic \u{2666}").as_deref(), Some("Cryogenic"));
        assert_eq!(enchant_name("\u{2605} Ghastly \u{2605}").as_deref(), Some("Ghastly"));
        assert_eq!(enchant_name("Hasty").as_deref(), Some("Hasty"));
        assert_eq!(enchant_name(" \u{25C6}\u{2605} "), None);
    }

    #[test]
    fn trait_names_are_the_image_labels_once_each() {
        let children = [
            pair("UIListLayout", "UIListLayout"),
            pair("ImageLabel", "Shiny"),
            pair("ImageLabel", "Shiny"),
            pair("Frame", "Glow"),
            pair("ImageLabel", " Sparkling "),
            pair("ImageLabel", UNREADABLE_NAME),
            pair("ImageLabel", ""),
        ];
        assert_eq!(trait_names(children), ["Shiny", "Sparkling"]);
        assert!(trait_names([]).is_empty());
    }

    #[test]
    fn track_fraction_gives_centre_and_width() {
        let track = rect(611.0, 1063.0, 827.0, 41.0);
        let (centre, width) = track_fraction(rect(700.0, 1063.0, 248.0, 41.0), track).expect("a fraction");
        assert!((width - 0.30).abs() < 0.001);
        assert!((centre - (700.0 + 124.0 - 611.0) / 827.0).abs() < 1e-6);
    }

    #[test]
    fn track_fraction_refuses_empty_and_garbage_widths() {
        let bar = rect(700.0, 0.0, 248.0, 41.0);
        assert_eq!(track_fraction(bar, rect(611.0, 0.0, 0.0, 41.0)), None);
        assert_eq!(track_fraction(bar, rect(611.0, 0.0, f32::NAN, 41.0)), None);
        assert_eq!(track_fraction(rect(700.0, 0.0, 0.0, 41.0), rect(611.0, 0.0, 827.0, 41.0)), None);
    }

    #[test]
    fn a_note_is_placed_by_its_centre_against_the_track() {
        // Read live during a Pinion's Aria reel: the track and a Note on its way down.
        let track = rect(611.0, 1083.0, 827.0, 33.0);
        let note = note_on_track(rect(680.0, 635.0, 124.0, 124.0), track).expect("a note");
        assert!((note.x - (680.0 + 62.0 - 611.0) / 827.0).abs() < 1e-6);
        assert!((note.width - 124.0 / 827.0).abs() < 1e-6);
        assert!((note.height - (1099.5 - 697.0) / 827.0).abs() < 1e-6);
        // Landed: its centre on the track's centre.
        let landed = note_on_track(rect(680.0, 1037.5, 124.0, 124.0), track).expect("a note");
        assert!(landed.height.abs() < 1e-6);
        assert_eq!(note_on_track(rect(680.0, 635.0, 124.0, 124.0), rect(611.0, 1083.0, 0.0, 33.0)), None);
    }

    #[test]
    fn star_eta_is_the_distance_at_two_tracks_per_second() {
        let spot = rect(1026.0, 1063.0, 41.0, 41.0);
        let eta = star_eta(rect(1563.0, 506.0, 41.0, 41.0), spot, 827.0).expect("an eta");
        assert!((eta - 0.468).abs() < 0.005);
        assert_eq!(star_eta(spot, spot, 827.0), Some(0.0));
        assert_eq!(star_eta(rect(1026.0, 1063.0 - 90_000.0, 41.0, 41.0), spot, 827.0), None);
        assert_eq!(star_eta(rect(f32::NAN, 506.0, 41.0, 41.0), spot, 827.0), None);
        assert_eq!(star_eta(rect(1563.0, 506.0, 41.0, 41.0), spot, 0.0), None);
    }

    /// PlayerGui with the aquarium window in it. Returns the tree and the window.
    fn aquarium_tree() -> (Tree, usize) {
        let mut tree = Tree::fisch();
        let hud = tree.add(tree.player_gui, "ScreenGui", "hud");
        let window = tree.frames(hud, &["safezone", "PersonalAquarium"]);
        (tree, window)
    }

    /// A text of `class` below `parent` that covers `area`.
    fn text_at(tree: &mut Tree, parent: usize, class: &str, text: &str, area: Rect) -> usize {
        let label = tree.add(parent, class, "Label");
        tree.spec(label).text = text.into();
        tree.spec(label).rect = area;
        label
    }

    #[test]
    fn a_claim_label_deep_inside_a_button_gives_the_button_area() {
        let (mut tree, window) = aquarium_tree();
        let button = tree.add(window, "ImageButton", "Collect");
        tree.spec(button).rect = rect(300.0, 200.0, 120.0, 40.0);
        let padding = tree.frames(button, &["Holder", "Padding"]);
        text_at(&mut tree, padding, "TextLabel", "CLAIM ALL", rect(330.0, 210.0, 60.0, 20.0));
        text_at(&mut tree, window, "TextButton", "claim", rect(10.0, 20.0, 30.0, 40.0));
        text_at(&mut tree, window, "TextLabel", "Claim", rect(500.0, 20.0, 30.0, 40.0));
        text_at(&mut tree, window, "TextLabel", "Feed", rect(700.0, 20.0, 30.0, 40.0));
        let mut memory = MemoryGame::new(tree.bake().0);
        let mut zones = memory.claim_zones();
        zones.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(zones, [rect(10.0, 20.0, 30.0, 40.0), rect(300.0, 200.0, 120.0, 40.0), rect(500.0, 20.0, 30.0, 40.0)]);
    }

    #[test]
    fn a_claim_text_is_left_out_only_when_it_reads_as_hidden() {
        let (mut tree, window) = aquarium_tree();
        let area = rect(500.0, 20.0, 30.0, 40.0);
        let label = text_at(&mut tree, window, "TextLabel", "Claim", area);
        let (game, baked) = tree.bake();
        let mut memory = MemoryGame::new(game);
        assert_eq!(memory.claim_zones(), [area]);
        baked.set_visible(label, false);
        assert!(memory.claim_zones().is_empty());
        let mut blind = MemoryGame::new(tree.bake_without(&["Visible"]).0);
        assert_eq!(blind.claim_zones(), [area]);
    }

    /// The aquarium window with a Fish Food part and its list. Returns the tree, the window, the part and the list's scroller.
    fn food_list_tree() -> (Tree, usize, usize, usize) {
        let (mut tree, window) = aquarium_tree();
        let part = tree.frames(window, &["More", "FishFood"]);
        let list = tree.add(part, "Frame", "FoodList");
        tree.spec(list).rect = rect(0.0, 0.0, 1000.0, 500.0);
        let scroller = tree.add(list, "ScrollingFrame", "ScrollingFrame");
        tree.spec(scroller).rect = rect(897.0, 725.0, 398.0, 212.0);
        (tree, window, part, scroller)
    }

    /// The same with one food card. Returns the tree, the window, the part and the card's button.
    fn food_tree(button_class: &str, label: &str) -> (Tree, usize, usize, usize) {
        let (mut tree, window, part, scroller) = food_list_tree();
        let (_, button) = add_food(&mut tree, scroller, button_class, label, 100.0);
        (tree, window, part, button)
    }

    /// One more food card in the list, with its button at `x`. Returns the card and the button.
    fn add_food(tree: &mut Tree, scroller: usize, button_class: &str, label: &str, x: f32) -> (usize, usize) {
        let card = tree.add(scroller, "Frame", "Food");
        let button = tree.add(card, button_class, "Buy");
        tree.spec(button).rect = rect(x, 300.0, 80.0, 30.0);
        text_at(tree, button, "TextLabel", label, rect(x + 10.0, 305.0, 60.0, 20.0));
        (card, button)
    }

    /// A text named `name` below `parent`.
    fn named_text(tree: &mut Tree, parent: usize, name: &str, text: &str) {
        let label = tree.add(parent, "TextLabel", name);
        tree.spec(label).text = text.into();
    }

    #[test]
    fn a_food_card_is_read_with_its_name_its_button_text_and_its_amount() {
        let (mut tree, _, _, scroller) = food_list_tree();
        let (card, _) = add_food(&mut tree, scroller, "ImageButton", " Buy: 1500C$ ", 100.0);
        named_text(&mut tree, card, "FoodName", "Shrimp");
        named_text(&mut tree, card, "Amount", "\u{d7}2");
        let mut memory = MemoryGame::new(tree.bake().0);
        let wanted = FoodCard { name: "Shrimp".into(), label: "Buy: 1500C$".into(), button: rect(100.0, 300.0, 80.0, 30.0), amount: Some("\u{d7}2".into()) };
        assert_eq!(memory.food_cards(), [wanted]);
        assert_eq!(memory.food_list(), Some(rect(897.0, 725.0, 398.0, 212.0)));
    }

    #[test]
    fn food_cards_come_leftmost_first_with_the_rects_memory_holds_even_outside_the_list() {
        let (mut tree, _, _, scroller) = food_list_tree();
        add_food(&mut tree, scroller, "ImageButton", "Buy: 5C$", 1000.0);
        add_food(&mut tree, scroller, "ImageButton", "Use", 100.0);
        tree.add(scroller, "UIListLayout", "UIListLayout");
        let mut memory = MemoryGame::new(tree.bake().0);
        let cards = memory.food_cards();
        let read: Vec<(&str, &str, Option<&str>, f32)> =
            cards.iter().map(|card| (card.name.as_str(), card.label.as_str(), card.amount.as_deref(), card.button.x)).collect();
        assert_eq!(read, [("", "Use", None, 100.0), ("", "Buy: 5C$", None, 1000.0)], "neither rect is inside the list's clip");
    }

    #[test]
    fn a_card_without_a_buy_button_or_a_label_or_one_that_is_hidden_is_no_food_card() {
        for (class, label) in [("ImageButton", "Use"), ("TextButton", "Buy: 5C$")] {
            let (tree, ..) = food_tree(class, label);
            assert_eq!(MemoryGame::new(tree.bake().0).food_cards().len(), 1, "{class} {label}");
        }
        let (tree, ..) = food_tree("Frame", "Use");
        assert!(MemoryGame::new(tree.bake().0).food_cards().is_empty(), "a Buy that is no button");
        let (tree, _, _, button) = food_tree("ImageButton", "Use");
        let (game, baked) = tree.bake();
        let mut memory = MemoryGame::new(game);
        assert_eq!(memory.food_cards().len(), 1);
        baked.set_visible(button, false);
        assert!(memory.food_cards().is_empty(), "a hidden button");
    }

    #[test]
    fn the_profit_claim_button_is_a_claim_zone_and_never_a_food_card() {
        let (mut tree, window, ..) = food_tree("ImageButton", "Use");
        let profit = tree.frames(window, &["Profit", "Header"]);
        let claim = tree.add(profit, "ImageButton", "Claim");
        tree.spec(claim).rect = rect(400.0, 100.0, 90.0, 30.0);
        text_at(&mut tree, claim, "TextLabel", "Claim", rect(410.0, 105.0, 60.0, 20.0));
        let mut memory = MemoryGame::new(tree.bake().0);
        assert_eq!(memory.claim_zones(), [rect(400.0, 100.0, 90.0, 30.0)]);
        let buttons: Vec<Rect> = memory.food_cards().into_iter().map(|card| card.button).collect();
        assert_eq!(buttons, [rect(100.0, 300.0, 80.0, 30.0)]);
    }

    #[test]
    fn the_window_dump_lists_the_tree_and_never_holds_the_player_name() {
        use crate::fakegame::PLAYER_NAME;
        let (mut tree, window, part, _) = food_tree("ImageButton", "Use");
        tree.add_character();
        text_at(&mut tree, part, "TextLabel", &format!("{PLAYER_NAME}'s Aquarium"), rect(1.0, 2.0, 3.0, 4.0));
        tree.add(window, "Frame", &PLAYER_NAME.to_uppercase());
        let mut memory = MemoryGame::new(tree.bake().0);
        let dump = memory.window_dump().expect("a dump");
        assert!(dump.starts_with("PersonalAquarium [Frame] visible=true rect="), "{dump}");
        assert!(dump.contains("      FoodList [Frame] visible=true rect=0,0 1000x500"), "{dump}");
        assert!(dump.contains("text=\"Use\""), "{dump}");
        assert!(dump.contains("text=\"<player>'s Aquarium\""), "{dump}");
        assert!(!dump.to_lowercase().contains(&PLAYER_NAME.to_lowercase()), "{dump}");
    }

    #[test]
    fn the_reel_snapshot_lists_texts_and_images_and_never_holds_the_player_name() {
        use crate::fakegame::PLAYER_NAME;
        let mut tree = Tree::fisch();
        tree.add_character();
        let player_gui = tree.player_gui;
        let reel = tree.add(player_gui, "ScreenGui", "reel");
        let bar = tree.add(reel, "Frame", "bar");
        let icon = tree.add(bar, "ImageLabel", "icon");
        tree.spec(icon).text = "rbxassetid://123".into();
        text_at(&mut tree, bar, "TextLabel", &format!("{PLAYER_NAME} is reeling"), rect(1.0, 2.0, 3.0, 4.0));
        let mut memory = MemoryGame::new(tree.bake().0);
        let snapshot = memory.reel_snapshot().expect("a snapshot");
        assert!(snapshot.starts_with("reel [ScreenGui] visible=true rect="), "{snapshot}");
        assert!(snapshot.contains("  bar [Frame]"), "{snapshot}");
        assert!(snapshot.contains("text=\"<player> is reeling\""), "{snapshot}");
        assert!(snapshot.contains("image="), "{snapshot}");
        assert!(!snapshot.to_lowercase().contains(&PLAYER_NAME.to_lowercase()), "{snapshot}");
        let (tree, ..) = (Tree::fisch(), ());
        assert_eq!(MemoryGame::new(tree.bake().0).reel_snapshot(), None, "no reel GUI");
    }

    #[test]
    fn the_window_dump_stops_at_its_line_limit() {
        let (mut tree, window) = aquarium_tree();
        for _ in 0..70 {
            let card = tree.add(window, "Frame", "Card");
            for _ in 0..50 {
                tree.add(card, "Frame", "Part");
            }
        }
        let dump = MemoryGame::new(tree.bake().0).window_dump().expect("a dump");
        assert_eq!(dump.lines().count(), DUMP_LINES + 1);
        assert!(dump.ends_with("(cut at the line limit)"));
    }

    #[test]
    fn the_window_is_open_only_when_nothing_above_it_is_hidden() {
        let (tree, window) = aquarium_tree();
        let (game, baked) = tree.bake();
        let mut memory = MemoryGame::new(game);
        assert!(memory.window_open());
        baked.set_visible(window - 1, false);
        assert!(!memory.window_open(), "a hidden safezone hides the window");
        baked.set_visible(window - 1, true);
        baked.set_visible(window, false);
        assert!(!memory.window_open());
    }

    #[test]
    fn a_search_stops_reading_child_lists_at_the_limit() {
        let (mut tree, window) = aquarium_tree();
        for _ in 0..50 {
            let card = tree.add(window, "Frame", "Card");
            for _ in 0..50 {
                tree.add(card, "Frame", "Part");
            }
        }
        let (game, baked) = tree.bake();
        let memory = MemoryGame::new(game);
        let before = memory.game().process.read_count();
        let found = memory.descendants(baked.address(window));
        let reads = memory.game().process.read_count() - before;
        assert_eq!(found.len(), SEARCH_MAX);
        assert!(reads < 250, "{reads} reads");
    }

    /// The player's character with a power bar at `y_scale`. Returns the tree and the bar.
    fn charging_tree(y_scale: f32) -> (Tree, usize) {
        let mut tree = Tree::fisch();
        let character = tree.add_character();
        let root_part = tree.add(character, "Part", "HumanoidRootPart");
        let power = tree.add(root_part, "BillboardGui", "power");
        let bar = tree.frames(power, &["powerbar", "bar"]);
        tree.spec(bar).y_scale = y_scale;
        (tree, bar)
    }

    #[test]
    fn the_power_is_unknown_without_a_readable_character() {
        let mut nobody = MemoryGame::new(Tree::fisch().bake().0);
        assert_eq!(nobody.power_percent(), Ok(PowerRead::Unknown));
        let mut standing = Tree::fisch();
        standing.add_character();
        let mut standing = MemoryGame::new(standing.bake().0);
        assert_eq!(standing.power_percent(), Ok(PowerRead::NoBar));
        let (tree, bar) = charging_tree(0.25);
        let (game, baked) = tree.bake();
        let mut charging = MemoryGame::new(game);
        assert_eq!(charging.power_percent(), Ok(PowerRead::Percent(25.0)));
        baked.set_y_scale(bar, 1.5);
        assert_eq!(charging.power_percent(), Err(ReadFault::BadValue("the power bar")));
    }

    /// PlayerGui with a reel that has its track, fish, player bar and progress bar.
    fn reel_tree() -> Tree {
        let mut tree = Tree::fisch();
        let reel = tree.add(tree.player_gui, "ScreenGui", "reel");
        let track = tree.add(reel, "Frame", "bar");
        tree.spec(track).rect = rect(100.0, 400.0, 800.0, 40.0);
        let fish = tree.add(track, "Frame", "fish");
        tree.spec(fish).rect = rect(480.0, 400.0, 40.0, 40.0);
        let player_bar = tree.add(track, "Frame", "playerbar");
        tree.spec(player_bar).rect = rect(300.0, 400.0, 240.0, 40.0);
        let progress = tree.add(track, "Frame", "progress");
        tree.spec(progress).rect = rect(100.0, 450.0, 800.0, 10.0);
        let filled = tree.add(progress, "Frame", "bar");
        tree.spec(filled).rect = rect(100.0, 450.0, 200.0, 10.0);
        tree
    }

    #[test]
    fn a_fishing_tick_looks_player_gui_up_once() {
        let mut memory = MemoryGame::new(reel_tree().bake().0);
        let reads = |memory: &MemoryGame| memory.game().process.read_count();
        assert_eq!(memory.check_session(), Ok(()));
        let state = memory.reel().expect("a reel");
        memory.end_tick();
        let bars = state.bars.expect("the bars");
        assert!((bars.fish - 0.5).abs() < 1e-6 && (bars.bar_width - 0.3).abs() < 1e-6);
        assert_eq!(state.progress_percent, Some(25.0));

        // As it was before: every remembered instance looks PlayerGui up from the DataModel again.
        let start = reads(&memory);
        assert_eq!(memory.check_session(), Ok(()));
        memory.end_tick();
        assert!(memory.reel().is_ok());
        let uncached = reads(&memory) - start;

        let start = reads(&memory);
        assert_eq!(memory.check_session(), Ok(()));
        assert!(memory.reel().is_ok());
        memory.end_tick();
        let cached = reads(&memory) - start;

        let start = reads(&memory);
        assert!(memory.session.player_gui(&memory.game).is_some());
        let lookup = reads(&memory) - start;
        println!("reads per Fishing tick: {uncached} before, {cached} after ({lookup} per PlayerGui lookup)");
        assert_eq!(uncached - cached, 5 * lookup);
    }

    #[test]
    fn asset_id_reads_only_the_plain_form() {
        assert_eq!(asset_id("rbxassetid://77874785340452"), Some(77_874_785_340_452));
        assert_eq!(asset_id("  rbxassetid://77874785340452 "), Some(77_874_785_340_452));
        let refused = ["rbxassetid://", "rbxassetid://12a", "rbxassetid://-5", "rbxassetid://18446744073709551616", "https://www.roblox.com/asset/?id=5", ""];
        for image in refused {
            assert_eq!(asset_id(image), None, "{image}");
        }
    }

    /// A joined game with the harpoon minigame open: a live PULL button, the hidden templates (with a curse and
    /// a dark pull among them) and a half full bar. Returns the tree and the ScreenGui, the live button and the bar.
    fn minigame_tree() -> (Tree, [usize; 3]) {
        let mut tree = Tree::fisch();
        let gui = tree.add(tree.player_gui, "ScreenGui", MINIGAME);
        let zone = tree.add(gui, "Frame", SAFEZONE);
        let live = tree.add(zone, "ImageButton", "pull");
        tree.spec(live).rect = rect(400.0, 300.0, 150.0, 150.0);
        let templates = tree.add(zone, "Frame", "buttonTemplates");
        for name in ["pull", "darkpull", "curse"] {
            let template = tree.add(templates, "ImageButton", name);
            tree.spec(template).rect = rect(10.0, 10.0, 200.0, 200.0);
        }
        let track = tree.add(zone, "Frame", "progress");
        tree.spec(track).rect = rect(100.0, 900.0, 500.0, 10.0);
        let bar = tree.add(track, "Frame", "bar");
        tree.spec(bar).rect = rect(100.0, 900.0, 250.0, 10.0);
        (tree, [gui, live, bar])
    }

    #[test]
    fn the_live_pull_button_is_read_and_the_templates_never_are() {
        let (tree, _) = minigame_tree();
        let mut memory = MemoryGame::new(tree.bake().0);
        assert!(memory.minigame_open());
        assert_eq!(memory.pull(), Some(Pull { rect: rect(400.0, 300.0, 150.0, 150.0) }));
        let (mut templates_only, [_, live, _]) = minigame_tree();
        templates_only.spec(live).visible = false;
        assert_eq!(MemoryGame::new(templates_only.bake().0).pull(), None, "the visible templates are not the button");
        let mut closed = Tree::fisch();
        closed.add(closed.player_gui, "ScreenGui", "hud");
        let mut memory = MemoryGame::new(closed.bake().0);
        assert!(!memory.minigame_open());
        assert_eq!(memory.pull(), None);
        assert_eq!(HarpoonGame::progress(&mut memory), None);
    }

    #[test]
    fn a_switched_off_minigame_is_closed_and_has_no_pull() {
        let (mut tree, [gui, ..]) = minigame_tree();
        tree.spec(gui).enabled = false;
        let mut memory = MemoryGame::new(tree.bake().0);
        assert!(!memory.minigame_open());
        assert_eq!(memory.pull(), None);
    }

    #[test]
    fn the_bar_is_the_width_of_the_fill_over_the_width_of_the_track() {
        let (tree, _) = minigame_tree();
        assert_eq!(HarpoonGame::progress(&mut MemoryGame::new(tree.bake().0)), Some(0.5));
        let (mut tree, [.., bar]) = minigame_tree();
        tree.spec(bar).rect = rect(100.0, 900.0, 0.0, 10.0);
        assert_eq!(HarpoonGame::progress(&mut MemoryGame::new(tree.bake().0)), Some(0.0), "an empty bar is zero, not unreadable");
        tree.spec(bar).rect = rect(100.0, 900.0, 900.0, 10.0);
        assert_eq!(HarpoonGame::progress(&mut MemoryGame::new(tree.bake().0)), Some(1.0));
    }

    #[test]
    fn the_harpoon_gun_in_hand_is_equipped_and_one_on_the_hotbar_has_a_slot() {
        let mut empty_handed = Tree::fisch();
        empty_handed.add_character();
        assert_eq!(MemoryGame::new(empty_handed.bake().0).gun(), Gun::Unknown, "no hotbar to look in");
        let mut holding = Tree::fisch();
        let character = holding.add_character();
        holding.add(character, "Tool", "Steady Harpoon Gun");
        assert_eq!(MemoryGame::new(holding.bake().0).gun(), Gun::Equipped);
        let mut rod = Tree::fisch();
        let character = rod.add_character();
        rod.add(character, "Tool", "Flimsy Rod");
        let hotbar = rod.frames(rod.player_gui, &["backpack", "hotbar"]);
        for (name, x) in [("Steady Harpoon Gun", 200.0), ("Flimsy Rod", 100.0)] {
            let slot = rod.add(hotbar, "ImageButton", "ItemTemplate");
            rod.spec(slot).rect = rect(x, 900.0, 60.0, 60.0);
            let label = rod.add(slot, "TextLabel", "ItemName");
            rod.spec(label).text = name.into();
        }
        assert_eq!(MemoryGame::new(rod.bake().0).gun(), Gun::InSlot(2), "the rod is in hand, the gun is second from the left");
        let mut lost = Tree::fisch();
        let character = lost.add_character();
        lost.add(character, "Tool", "Flimsy Rod");
        lost.frames(lost.player_gui, &["backpack", "hotbar"]);
        assert_eq!(MemoryGame::new(lost.bake().0).gun(), Gun::Missing);
    }

    #[test]
    fn the_harpoon_slot_counts_from_the_left_whatever_the_listing_order() {
        let slot = |x: Option<f32>, name: &str| (x, name.to_string());
        let slots = [slot(Some(200.0), "Steady Harpoon Gun"), slot(Some(100.0), "Flimsy Rod"), slot(Some(300.0), "")];
        assert_eq!(harpoon_slot(&slots), Some(2));
        assert_eq!(harpoon_slot(&[slot(None, "Harpoon Gun"), slot(Some(5.0), "Rod")]), Some(2), "no place goes last");
        assert_eq!(harpoon_slot(&[slot(Some(1.0), "Harpoon Gun Skin")]), None);
        assert_eq!(harpoon_slot(&[]), None);
    }

    #[test]
    fn the_hidden_nuke_template_is_no_minigame_and_the_shown_one_reads_its_needle() {
        use crate::nuke::{NukeGame, NukeState};
        let mut tree = Tree::fisch();
        let parts = add_nuke(&mut tree);
        let (game, baked) = tree.bake();
        let mut memory = MemoryGame::new(game);
        assert_eq!(memory.nuke_minigame(), None, "the template has no size");
        baked.set_rect(parts.marker, NUKE_ON_SCREEN);
        set_nuke_angle(&baked, parts.pointer, -21.5);
        assert_eq!(memory.nuke_minigame(), Some(NukeState { angle_deg: Some(-21.5), seconds_left: Some(9), finished: false }));
        baked.set_f32(parts.pointer, ROTATION_CACHE_OFFSET + 4, 0.9);
        assert_eq!(memory.nuke_minigame().map(|state| state.angle_deg), Some(None), "a cache that disagrees is no angle");
        set_nuke_angle(&baked, parts.pointer, 0.0);
        baked.set_visible(parts.finished, true);
        assert!(memory.nuke_minigame().is_some_and(|state| state.finished));
        baked.set_rect(parts.marker, Rect { x: 400.0, y: 3448.0, w: 200.0, h: 100.0 });
        assert_eq!(memory.nuke_minigame(), None, "sliding away below the screen is over");
    }

    #[test]
    fn the_nuke_end_signals_are_read_with_the_gauge_slid_away() {
        use crate::nuke::NukeGame;
        let mut tree = Tree::fisch();
        let parts = add_nuke(&mut tree);
        let (game, baked) = tree.bake();
        let mut memory = MemoryGame::new(game);
        let signals = memory.nuke_signals().expect("the template is there");
        assert_eq!(
            (signals.finished_visible, signals.finished_transparency, signals.center_visible, signals.gui_enabled, signals.success_playing, signals.fail_playing),
            (Some(false), Some(0.0), Some(true), Some(true), Some(false), Some(false))
        );
        baked.set_rect(parts.center, Rect { x: 205.0, y: 3174.0, w: 1638.0, h: 410.0 });
        baked.set_rect(parts.marker, Rect { x: 400.0, y: 3448.0, w: 200.0, h: 100.0 });
        baked.set_visible(parts.finished, true);
        baked.set_playing(parts.success, true);
        baked.set_text_transparency(parts.finished, 0.25);
        assert_eq!(memory.nuke_minigame(), None, "the gauge is gone");
        let signals = memory.nuke_signals().expect("still there");
        assert_eq!((signals.finished_visible, signals.finished_transparency, signals.center_y), (Some(true), Some(0.25), Some(3174.0)));
        assert_eq!((signals.success_playing, signals.fail_playing), (Some(true), Some(false)));
        let unsure = tree_without_sound_offsets();
        assert_eq!(unsure.map(|signals| (signals.success_playing, signals.finished_transparency)), Some((None, None)), "offsets the feed lacks read as unknown");
    }

    fn tree_without_sound_offsets() -> Option<crate::nuke::EndSignals> {
        use crate::nuke::NukeGame;
        let mut tree = Tree::fisch();
        add_nuke(&mut tree);
        let (game, _baked) = tree.bake_without(&["SoundIsPlaying", "TextTransparency"]);
        MemoryGame::new(game).nuke_signals()
    }
}
