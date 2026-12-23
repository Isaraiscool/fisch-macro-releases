// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! A boss's attacks on the reel bar (Wrath of Olympus): swords, arrows and falling spears. All numbers come from
//! one recorded fight (2026-12-21, docs/FINDINGS.md "Boss attacks on the bar"): 6 swords, 4 arrows, 1 spear.
//!
//! - Sword: an upright image on the track. It swings about 1 s after it shows and strikes 1.16 s after.
//! - Arrow: an image that flies in from just outside the screen on a fixed arc and lands 0.78 s after.
//! - Spear: a frame on the track (`reel.bar.Frame`) warns of it and it strikes there 1.6 s after.

use super::{Hazard, HazardKind};
use crate::instance::Rect;
use std::time::Instant;

const SWORD_STRIKES_S: f64 = 1.16;
const SPEAR_STRIKES_S: f64 = 1.6;
/// Half of the track a sword strikes around its centre. A bar that ended 37 px from the centre was hit and one
/// 135 px away was not; the swung image reaches 73 px.
const SWORD_HALF: f32 = 60.0 / 827.0;
/// Room added on each side of the spear's warning frame.
const SPEAR_PAD: f32 = 0.02;
/// The arrow's arc, in screen heights and seconds: its top, when it is there, and how fast it falls away from it.
const ARC_TOP: f64 = 0.5656;
const ARC_TOP_S: f64 = 0.2;
const ARC_FALL: f64 = 0.8986;
const ARROW_LANDS_S: f64 = 0.78;
/// An arrow starts this far outside the screen, in screen widths.
const ARROW_START: f64 = 0.05;
/// Its landing is worked out once it has flown this long: within 6 px of the truth on all four recorded arrows.
const ARROW_READ_S: f64 = 0.05;
/// Past this the arc is too flat to tell the time from the height.
const ARROW_READ_END_S: f64 = 0.17;
/// The arrow's tip is this far ahead of its centre when it lands, as a share of the track.
const ARROW_TIP: f32 = 80.0 / 827.0;
/// Room added around the arrow's landing for the error of the estimate.
const ARROW_PAD: f32 = 0.01;
/// The same address at a place this far off is a new attack, in screen widths. Swords and spears stand still.
const MOVED: f32 = 0.01;
/// Most images looked at in one tick.
const PARTS_MAX: usize = 32;

/// Where in the reel GUI an image or frame was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A `reel.ImageLabel`.
    Screen,
    /// A `reel.bar.Frame`.
    Track,
}

/// One shown image or frame that may be an attack.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub id: usize,
    pub place: Place,
    pub rect: Rect,
}

/// The track and the screen (width and height) in the same pixels.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub track: Rect,
    pub screen: (f32, f32),
}

impl View {
    /// The track sits in the middle of the screen. When it does not, the two are not in the same pixels and an
    /// arrow's arc cannot be read.
    fn agrees(&self) -> bool {
        let middle = self.track.x + self.track.w / 2.0;
        self.screen.1 > 0.0 && (middle - self.screen.0 / 2.0).abs() < 0.02 * self.screen.0
    }
}

#[derive(Debug, Clone, Copy)]
struct Seen {
    id: usize,
    kind: HazardKind,
    /// Centre when first seen, in pixels.
    first: f32,
    /// When it strikes and the struck part of the track (left, width). `None` for an arrow not worked out yet.
    strike: Option<(Instant, f32, f32)>,
}

/// Follows every attack shown on the reel, by the address of its image.
#[derive(Debug, Default)]
pub struct BossAttacks {
    seen: Vec<Seen>,
}

fn middle(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

fn after(at: Instant, seconds: f64) -> Instant {
    at + std::time::Duration::from_secs_f64(seconds.max(0.0))
}

/// What a part that has just shown is. `None` for a part that is no attack or cannot be told.
fn kind_of(part: Part, view: View) -> Option<HazardKind> {
    let (x, y) = middle(part.rect);
    let track = view.track;
    let on_track = (track.x..=track.x + track.w).contains(&x);
    if part.place == Place::Track {
        let share = part.rect.w / track.w;
        return (on_track && (0.02..0.2).contains(&share)).then_some(HazardKind::Spear);
    }
    let shape = part.rect.w / part.rect.h;
    let level = (y - middle(track).1).abs() < 0.05 * track.w;
    if on_track && level && (0.4..0.8).contains(&shape) {
        return Some(HazardKind::Sword);
    }
    let outside = x < 0.05 * view.screen.0 || x > 0.95 * view.screen.0;
    (outside && view.agrees() && (1.3..1.9).contains(&shape)).then_some(HazardKind::Arrow)
}

/// Seconds an arrow has flown, from its height, while it is still on the way up.
fn flown(height: f64) -> f64 {
    ARC_TOP_S - ((height - ARC_TOP).max(0.0) / ARC_FALL).sqrt()
}

/// Seconds until the arrow lands and the part of the track it strikes.
fn landing(rect: Rect, from_left: bool, view: View) -> Option<(f64, f32, f32)> {
    let (width, height) = (f64::from(view.screen.0), f64::from(view.screen.1));
    let (x, y) = middle(rect);
    let time = flown(f64::from(y) / height);
    if !(ARROW_READ_S..=ARROW_READ_END_S).contains(&time) {
        return None;
    }
    let start = if from_left { -ARROW_START * width } else { (1.0 + ARROW_START) * width };
    let lands = start + (f64::from(x) - start) * ARROW_LANDS_S / time;
    let centre = (lands as f32 - view.track.x) / view.track.w;
    let left = if from_left { centre } else { centre - ARROW_TIP };
    Some((ARROW_LANDS_S - time, left - ARROW_PAD, ARROW_TIP + 2.0 * ARROW_PAD))
}

impl BossAttacks {
    /// The attacks that have not struck yet, from every part shown at `at`.
    pub fn read(&mut self, at: Instant, parts: &[Part], view: View) -> Vec<Hazard> {
        let sane = view.track.w > 0.0;
        let parts = &parts[..if sane { parts.len().min(PARTS_MAX) } else { 0 }];
        self.seen.retain(|seen| match parts.iter().find(|part| part.id == seen.id) {
            Some(part) => !Self::replaced(seen, part, view),
            // The spear's warning goes away a second before the spear lands.
            // A sword missing from one read would come back as a new one and seem to strike later than it does.
            None => seen.kind != HazardKind::Arrow && seen.strike.is_some_and(|(when, ..)| when > at),
        });
        for part in parts {
            match self.seen.iter_mut().find(|seen| seen.id == part.id) {
                Some(seen) => Self::follow(seen, at, part.rect, view),
                None => self.seen.extend(Self::first_seen(at, *part, view)),
            }
        }
        let strikes = self.seen.iter().filter_map(|seen| seen.strike.map(|strike| (seen.kind, strike)));
        let coming = strikes.filter(|(_, (when, ..))| *when > at);
        coming.map(|(kind, (when, x, width))| Hazard { x, width, eta: Some(when.duration_since(at).as_secs_f32()), kind }).collect()
    }

    /// The game reused the address for another attack at another place.
    fn replaced(seen: &Seen, part: &Part, view: View) -> bool {
        seen.kind != HazardKind::Arrow && (middle(part.rect).0 - seen.first).abs() > MOVED * view.screen.0.max(view.track.w)
    }

    fn first_seen(at: Instant, part: Part, view: View) -> Option<Seen> {
        let kind = kind_of(part, view)?;
        let first = middle(part.rect).0;
        let centre = (first - view.track.x) / view.track.w;
        let strike = match kind {
            HazardKind::Sword => Some((after(at, SWORD_STRIKES_S), centre - SWORD_HALF, 2.0 * SWORD_HALF)),
            HazardKind::Spear => {
                let width = part.rect.w / view.track.w + 2.0 * SPEAR_PAD;
                Some((after(at, SPEAR_STRIKES_S), centre - width / 2.0, width))
            }
            _ => None,
        };
        Some(Seen { id: part.id, kind, first, strike })
    }

    /// Works out an arrow's landing once, so the spot stays put for the rest of its flight.
    fn follow(seen: &mut Seen, at: Instant, rect: Rect, view: View) {
        if seen.kind == HazardKind::Arrow && seen.strike.is_none() {
            let from_left = seen.first < view.screen.0 / 2.0;
            seen.strike = landing(rect, from_left, view).map(|(left_s, x, width)| (after(at, left_s), x, width));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const VIEW: View = View { track: Rect { x: 610.6, y: 1083.3, w: 826.8, h: 33.1 }, screen: (2048.0, 1280.0) };

    fn part(id: usize, place: Place, centre: (f32, f32), size: (f32, f32)) -> Part {
        let rect = Rect { x: centre.0 - size.0 / 2.0, y: centre.1 - size.1 / 2.0, w: size.0, h: size.1 };
        Part { id, place, rect }
    }

    fn sword(id: usize, x: f32) -> Part {
        part(id, Place::Screen, (x, 1111.0), (73.7, 127.1))
    }

    fn arrow(id: usize, x: f32, y: f32) -> Part {
        part(id, Place::Screen, (x, y), (200.7, 127.1))
    }

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_sword_strikes_where_it_stands_and_is_gone_after() {
        let (mut attacks, t) = (BossAttacks::default(), Instant::now());
        // Recorded: shown at 1209 px, a bar over 944 to 1211 px was hit 1158 ms later.
        let first = attacks.read(t, &[sword(1, 1209.0)], VIEW);
        assert_eq!((first.len(), first[0].kind), (1, HazardKind::Sword));
        assert!(first[0].x < 0.7238 && first[0].x + first[0].width > 0.7238);
        let later = attacks.read(ms(t, 1000), &[sword(1, 1209.0)], VIEW);
        assert_eq!(later[0].x, first[0].x);
        assert!((later[0].eta.expect("a time") - 0.16).abs() < 0.001);
        // It stays on screen for a while after the strike.
        assert!(attacks.read(ms(t, 1300), &[sword(1, 1209.0)], VIEW).is_empty());
        // The address used again elsewhere is a new sword.
        let again = attacks.read(ms(t, 1400), &[sword(1, 800.0)], VIEW);
        assert!((again[0].eta.expect("a time") - 1.16).abs() < 0.001);
    }

    #[test]
    fn the_recorded_arrows_land_where_they_were_seen_to() {
        // First sight, and the landing taken from the straight line of the whole flight.
        let recorded = [(2133.0, 764.4, 994.0), (-87.6, 765.7, 1181.0), (2133.2, 765.3, 812.0), (2141.4, 766.2, 1278.0)];
        for (from, y, lands) in recorded {
            let (mut attacks, t) = (BossAttacks::default(), Instant::now());
            assert!(attacks.read(t, &[arrow(7, from, y)], VIEW).is_empty(), "too early to tell");
            // 90 ms after the start, on the straight line from the start to the landing.
            let start = if from < 0.0 { -102.4 } else { 2150.4 };
            let x = start + (lands - start) * 0.09 / 0.78;
            let height = (ARC_TOP + ARC_FALL * 0.11 * 0.11) as f32 * 1280.0;
            let seen = attacks.read(ms(t, 80), &[arrow(7, x, height)], VIEW);
            assert_eq!((seen.len(), seen[0].kind), (1, HazardKind::Arrow));
            let centre = (lands - 610.6) / 826.8;
            assert!(seen[0].x <= centre && centre <= seen[0].x + seen[0].width, "{lands}");
            assert!((seen[0].eta.expect("a time") - 0.69).abs() < 0.01);
            // The spot does not move with later readings.
            let next = attacks.read(ms(t, 90), &[arrow(7, x + 30.0, height)], VIEW);
            assert_eq!(next[0].x, seen[0].x);
        }
    }

    #[test]
    fn a_spear_strikes_its_warning_frame_even_as_it_shrinks() {
        let (mut attacks, t) = (BossAttacks::default(), Instant::now());
        let frame = |w| part(3, Place::Track, (814.0, 1100.0), (w, 33.1));
        let first = attacks.read(t, &[frame(66.1)], VIEW);
        assert_eq!(first[0].kind, HazardKind::Spear);
        let later = attacks.read(ms(t, 600), &[frame(25.0)], VIEW);
        assert_eq!((later[0].x, later[0].width), (first[0].x, first[0].width));
        // The game takes the frame away a second before the spear lands.
        assert_eq!(attacks.read(ms(t, 700), &[], VIEW).len(), 1, "still coming down");
        assert!(attacks.read(ms(t, 1650), &[], VIEW).is_empty());
    }

    #[test]
    fn other_images_and_a_screen_in_other_pixels_are_no_attack() {
        let (mut attacks, t) = (BossAttacks::default(), Instant::now());
        let whole = part(1, Place::Screen, (1024.0, 640.0), (2048.0, 1280.0));
        let falling = part(2, Place::Screen, (814.0, -23.0), (331.8, 205.3));
        let high = part(3, Place::Screen, (900.0, 300.0), (73.7, 127.1));
        assert!(attacks.read(t, &[whole, falling, high], VIEW).is_empty());
        let other = View { screen: (1024.0, 640.0), ..VIEW };
        attacks.read(t, &[arrow(4, -88.0, 766.0)], other);
        assert!(attacks.read(ms(t, 80), &[arrow(4, 40.0, 737.0)], other).is_empty());
        let empty = View { track: Rect { w: 0.0, ..VIEW.track }, ..VIEW };
        assert!(attacks.read(t, &[sword(5, 1209.0)], empty).is_empty());
    }
}
