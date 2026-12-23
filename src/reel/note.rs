// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Pinion's Aria's falling Notes. Follows each Note down from tick to tick,
//! measures how fast it falls and says when it will land. A Note falls
//! straight down, so it is known again by its place along the track.

use super::{Note, Sample, Track};

/// Two readings this close along the track are the same Note.
const SAME_NOTE_X: f64 = 0.01;
/// A reading this much higher than the Note was is a new Note at the same place.
const RISE_SLACK: f64 = 0.05;
/// Seconds of readings the fall speed is fitted over.
const SPEED_SPAN_S: f64 = 0.4;
/// A Note not read for this long is forgotten.
const FORGET_S: f64 = 0.3;
/// Most Notes followed at once.
const MAX_FOLLOWED: usize = 16;
/// Slowest fall, in track widths a second, that is believed. Slower means the speed is not known yet.
const MIN_FALL_SPEED: f64 = 0.02;
/// A longer time to land is not believed.
const MAX_LAND_S: f64 = 10.0;

/// A Note that has not landed yet, as read this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Falling {
    /// Centre along the track, where it lands.
    pub x: f64,
    pub width: f64,
    /// Seconds until it lands, once its fall speed has been measured.
    pub land_in: Option<f64>,
}

#[derive(Debug, Clone)]
struct Followed {
    x: f64,
    width: f64,
    heights: Track,
    seen: f64,
}

impl Followed {
    fn last_height(&self) -> f64 {
        self.heights.last().map_or(f64::INFINITY, |sample| sample.x)
    }

    /// Seconds until the Note lands, from its height and its fitted fall speed.
    fn land_in(&self) -> Option<f64> {
        let height = self.heights.last()?.x;
        let speed = -self.heights.line()?.v;
        if speed < MIN_FALL_SPEED {
            return None;
        }
        let land_in = height.max(0.0) / speed;
        (land_in <= MAX_LAND_S).then_some(land_in)
    }
}

/// Follows the Notes from tick to tick.
#[derive(Debug, Clone, Default)]
pub(super) struct NoteTracker {
    followed: Vec<Followed>,
}

impl NoteTracker {
    /// Takes the Notes read at controller time `t` and returns them with their time to land.
    pub fn update(&mut self, t: f64, notes: &[Note]) -> Vec<Falling> {
        for note in notes {
            let (x, width, height) = (f64::from(note.x), f64::from(note.width), f64::from(note.height));
            let sane = x.is_finite() && (-0.1..=1.1).contains(&x) && width.is_finite() && width > 0.0 && height.is_finite();
            if !sane {
                continue;
            }
            let same = |followed: &&mut Followed| {
                followed.seen < t && (followed.x - x).abs() < SAME_NOTE_X && height <= followed.last_height() + RISE_SLACK
            };
            let index = match self.followed.iter_mut().position(|followed| same(&followed)) {
                Some(index) => index,
                None => {
                    self.followed.push(Followed { x, width, heights: Track::new(SPEED_SPAN_S), seen: t });
                    self.followed.len() - 1
                }
            };
            let followed = &mut self.followed[index];
            followed.seen = t;
            followed.width = width;
            followed.heights.push(Sample { t, x: height });
        }
        self.followed.retain(|followed| t - followed.seen < FORGET_S);
        if self.followed.len() > MAX_FOLLOWED {
            self.followed.sort_by(|a, b| b.seen.total_cmp(&a.seen));
            self.followed.truncate(MAX_FOLLOWED);
        }
        let shown = self.followed.iter().filter(|followed| followed.seen == t);
        shown.map(|followed| Falling { x: followed.x, width: followed.width, land_in: followed.land_in() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(x: f32, height: f32) -> Note {
        Note { x, width: 0.15, height }
    }

    #[test]
    fn fall_speed_gives_the_time_to_land() {
        let mut tracker = NoteTracker::default();
        let mut last = Vec::new();
        for i in 0..20 {
            let t = f64::from(i) * 0.02;
            // Falls 0.5 track widths a second from 1 track width up.
            last = tracker.update(t, &[note(0.3, (1.0 - 0.5 * t) as f32)]);
        }
        assert_eq!(last.len(), 1);
        let land_in = last[0].land_in.expect("time to land");
        // At t = 0.38 the Note is 0.81 up: 1.62 s to go.
        assert!((land_in - 1.62).abs() < 0.02, "{land_in}");
    }

    #[test]
    fn notes_at_two_places_are_followed_apart() {
        let mut tracker = NoteTracker::default();
        let mut last = Vec::new();
        for i in 0..10 {
            let t = f64::from(i) * 0.02;
            let fall = (0.4 * t) as f32;
            last = tracker.update(t, &[note(0.2, 1.0 - fall), note(0.7, 0.5 - fall)]);
        }
        assert_eq!(last.len(), 2);
        let near = last.iter().find(|falling| falling.x > 0.5).and_then(|falling| falling.land_in).expect("near note");
        let far = last.iter().find(|falling| falling.x < 0.5).and_then(|falling| falling.land_in).expect("far note");
        assert!(near < far, "{near} {far}");
    }

    #[test]
    fn a_new_note_at_the_same_place_starts_again() {
        let mut tracker = NoteTracker::default();
        tracker.update(0.0, &[note(0.5, 0.1)]);
        tracker.update(0.02, &[note(0.5, 0.09)]);
        let fresh = tracker.update(0.04, &[note(0.5, 1.2)]);
        // A Note higher up is a new one: its speed is not measured yet.
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].land_in, None);
    }
}
