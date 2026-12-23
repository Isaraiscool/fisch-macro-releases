// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Reel minigame controller. All positions are track fractions (0 = left end,
//! 1 = right end). Nothing here takes a rod name: bar physics are learned live.

use std::collections::VecDeque;
use std::time::Instant;

pub(crate) mod adaptive;
pub mod boss;
mod damage;
mod destination;
mod hazard;
mod note;
mod response;
mod route;
mod stakes;
#[cfg(test)]
mod sim;

pub use adaptive::AdaptiveController;

/// A value unchanged for this long is stored again, so a still object reads as
/// zero speed instead of as a missing sample.
const STILL_GAP_S: f64 = 0.05;
/// Requiem: shortest time between two presses. Its passive snaps the line on spammed input (past 7 clicks a
/// second); this keeps any one second to 7 presses at most.
pub const MIN_PRESS_GAP: std::time::Duration = std::time::Duration::from_millis(150);
/// Shortest sample span a line fit accepts.
const MIN_LINE_SPAN_S: f64 = 0.008;

/// How the bar follows the fish.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReelStyle {
    /// Aims ahead, at where the fish is predicted to stop. Faster, keeps the fish nearer the bar's edge.
    #[default]
    Dynamic,
    /// Keeps the fish in the middle of the bar and does not lead it.
    Precise,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReelSettings {
    #[serde(default)]
    pub style: ReelStyle,
    /// Aim for perfect catches: keep the fish centred and dodge every bar attack, even ones that can only be partly escaped.
    #[serde(default)]
    pub perfect_catch: bool,
    pub aggressiveness: f32,
    pub latency_ms: u32,
    pub edge_margin: f32,
}

/// One Noiseform zone (`reel.bar.beamZone`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamZone {
    /// Left edge.
    pub x: f32,
    pub width: f32,
    /// Asset id of the zone's `Symbol` image.
    pub symbol: u64,
}

/// Noiseform state for one tick. `None` on the snapshot means "not read".
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BeamSnapshot {
    /// Asset ids of the visible `reel.BeamWarning*` images, in child order. An old warning can stay
    /// visible, so the tracker takes the one that newly appeared.
    pub warnings: Vec<u64>,
    pub zones: Vec<BeamZone>,
    /// True while any `reel.bar.Laser` exists.
    pub lasers: bool,
}

/// What an attack on the bar is, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HazardKind {
    /// A falling star (`reel.bar.starTemplate`).
    Star,
    /// A boss's sword (`reel.ImageLabel`) that swings where it stands.
    Sword,
    /// A boss's arrow (`reel.ImageLabel`) that flies in from the side.
    Arrow,
    /// A boss's spear that falls on a warned spot (`reel.bar.Frame`).
    Spear,
}

impl HazardKind {
    /// Every kind, for tests that go over all of them.
    #[cfg(test)]
    pub const ALL: [HazardKind; 4] = [HazardKind::Star, HazardKind::Sword, HazardKind::Arrow, HazardKind::Spear];

    pub fn label(self) -> &'static str {
        match self {
            HazardKind::Star => "Star",
            HazardKind::Sword => "Boss sword",
            HazardKind::Arrow => "Boss arrow",
            HazardKind::Spear => "Boss spear",
        }
    }

    /// True for an attack that does real damage: every boss attack (Isara, 2026-12-21). Only these are dodged with
    /// `AttackMode::OnlyDeadly`.
    ///
    /// - Star: not deadly. A hit costs about 0.9 % progress and the catch goes on (docs/FINDINGS.md, "Falling
    ///   stars on the bar": a volley of 7 hits cost about 0.9 % each and the fish was still caught).
    ///
    /// - Boss sword: deadly. Each of the three recorded hits cost 10 to 12 % progress, and that fight was lost.
    /// - Boss arrow: deadly. The two recorded hits cost 3 and 4 %, and they come in bursts of 3 or 4.
    /// - Boss spear: counted as deadly. The one recorded spear missed, so what a hit costs is not known.
    pub fn is_deadly(self) -> bool {
        match self {
            HazardKind::Star => false,
            HazardKind::Sword | HazardKind::Arrow | HazardKind::Spear => true,
        }
    }
}

/// Which attacks on the bar the reel moves away from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttackMode {
    /// Every attack is dodged when it can be.
    #[default]
    DodgeAll,
    /// Only attacks that do real damage are dodged (`HazardKind::is_deadly`). The bar stays
    /// with the fish through the rest and takes the hit.
    OnlyDeadly,
    /// No attack is dodged: the bar always stays with the fish.
    Ignore,
}

impl AttackMode {
    /// Whether an attack of this kind is dodged.
    pub fn dodges(self, kind: HazardKind) -> bool {
        match self {
            AttackMode::DodgeAll => true,
            AttackMode::OnlyDeadly => kind.is_deadly(),
            AttackMode::Ignore => false,
        }
    }

    /// For the log: "attacks dodged", "attacks only deadly", "attacks ignored".
    pub fn label(self) -> &'static str {
        match self {
            AttackMode::DodgeAll => "attacks dodged",
            AttackMode::OnlyDeadly => "attacks only deadly",
            AttackMode::Ignore => "attacks ignored",
        }
    }
}

/// What a rod profile changes in the reel. The default changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReelProfile {
    /// Perfect catch on or off for this rod. `None` keeps the config's setting.
    pub perfect_catch: Option<bool>,
    pub attacks: AttackMode,
}

/// A spot on the track that is about to be struck. The bar must not be on it at the impact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hazard {
    /// Left edge.
    pub x: f32,
    pub width: f32,
    /// Seconds to the impact, when known. Unknown counts as "any moment".
    pub eta: Option<f32>,
    pub kind: HazardKind,
}

/// One falling Note of the Pinion's Aria rod (`reel.bar.noteContainer.note*`). Catching it with the bar helps
/// the catch and missing it hurts. A Note falls straight down, so its place along the track does not change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Note {
    /// Centre along the track: where the Note lands.
    pub x: f32,
    pub width: f32,
    /// How far the Note's centre is above the track's centre, in track widths. It lands at 0.
    pub height: f32,
}

#[derive(Debug, Clone)]
pub struct ReelSnapshot {
    /// Progress of the catch in percent, when it can be read.
    pub progress: Option<f32>,
    pub at: Instant,
    pub fish: f32,
    pub bar_center: f32,
    /// Read live every tick; it varies between rods and during a catch.
    pub bar_width: f32,
    /// What the mouse really is.
    pub holding: bool,
    /// From memory, if a source is ever found.
    pub known_destination: Option<f32>,
    pub beams: Option<BeamSnapshot>,
    /// Attacks on the bar that have not struck yet. Empty when there are none or none could be read.
    pub hazards: Vec<Hazard>,
    /// Falling Notes that have not landed yet. Empty for every rod but Pinion's Aria.
    pub notes: Vec<Note>,
    /// Resonance is on (a `resonanceNote` on the fish is shown): the fish follows the bar.
    pub resonance: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReelDecision {
    Hold,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReelOutput {
    pub decision: ReelDecision,
    /// Predicted fish stop point, for the GUI preview.
    pub destination: f32,
    /// Where the controller wants the bar centre.
    pub aim: f32,
}

pub trait ReelController {
    fn reset(&mut self);
    /// The bars could not be read and the button was let go: what the bar is doing is no longer known.
    /// What was learned about the bar in this catch is kept.
    fn bars_lost(&mut self) {}
    /// The Requiem rod is equipped, or no longer is.
    fn set_requiem(&mut self, on: bool) {
        let _ = on;
    }
    /// The equipped rod's profile, or the default when no profile applies. Kept across catches.
    fn set_rod_profile(&mut self, profile: ReelProfile) {
        let _ = profile;
    }
    fn decide(&mut self, snapshot: &ReelSnapshot) -> ReelOutput;
}

/// A position at a time, in seconds since the controller's first snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    pub t: f64,
    pub x: f64,
}

/// A straight-line fit: position `x` and speed `v` at time `t`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    pub t: f64,
    pub x: f64,
    pub v: f64,
}

/// Recent samples of one moving thing. The game redraws at its frame rate, so
/// repeated reads of the same frame are dropped.
#[derive(Debug, Clone)]
pub(crate) struct Track {
    samples: VecDeque<Sample>,
    span: f64,
    /// How long a reading must stay the same before it counts as standing still.
    still_gap: f64,
}

impl Track {
    pub fn new(span: f64) -> Self {
        Self { samples: VecDeque::new(), span, still_gap: STILL_GAP_S }
    }

    /// A track that takes a repeated reading as standing still only after `still_gap` seconds.
    pub fn with_still_gap(span: f64, still_gap: f64) -> Self {
        Self { still_gap, ..Self::new(span) }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn last(&self) -> Option<Sample> {
        self.samples.back().copied()
    }

    pub fn duration(&self) -> f64 {
        match (self.samples.front(), self.samples.back()) {
            (Some(first), Some(last)) => last.t - first.t,
            _ => 0.0,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Sample> + Clone + '_ {
        self.samples.iter().copied()
    }

    /// True when the sample would be stored (a new frame, or a still value).
    pub fn is_fresh(&self, sample: Sample) -> bool {
        match self.samples.back() {
            Some(last) => sample.x != last.x || sample.t - last.t >= self.still_gap,
            None => true,
        }
    }

    /// Stores the sample unless it repeats the last frame. Returns whether it was stored.
    pub fn push(&mut self, sample: Sample) -> bool {
        if !self.is_fresh(sample) {
            return false;
        }
        self.samples.push_back(sample);
        while self.samples.len() > 2 && self.samples[0].t < sample.t - self.span {
            self.samples.pop_front();
        }
        true
    }

    pub fn keep_last(&mut self, count: usize) {
        while self.samples.len() > count {
            self.samples.pop_front();
        }
    }

    pub fn line(&self) -> Option<Line> {
        fit_line(self.iter())
    }
}

/// Least-squares line through the samples.
pub(crate) fn fit_line(samples: impl Iterator<Item = Sample> + Clone) -> Option<Line> {
    let count = samples.clone().count();
    if count < 2 {
        return None;
    }
    let n = count as f64;
    let t_mean = samples.clone().map(|s| s.t).sum::<f64>() / n;
    let x_mean = samples.clone().map(|s| s.x).sum::<f64>() / n;
    let spread: f64 = samples.clone().map(|s| (s.t - t_mean).powi(2)).sum();
    let first = samples.clone().next()?.t;
    let last = samples.clone().last()?.t;
    if last - first < MIN_LINE_SPAN_S || spread <= 0.0 {
        return None;
    }
    let cross: f64 = samples.map(|s| (s.t - t_mean) * (s.x - x_mean)).sum();
    Some(Line { t: t_mean, x: x_mean, v: cross / spread })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_attack_mode_dodges_the_kinds_it_says() {
        for kind in HazardKind::ALL {
            assert!(AttackMode::DodgeAll.dodges(kind), "{}", kind.label());
            assert!(!AttackMode::Ignore.dodges(kind), "{}", kind.label());
            assert_eq!(AttackMode::OnlyDeadly.dodges(kind), kind.is_deadly(), "{}", kind.label());
        }
        assert!(!HazardKind::Star.is_deadly());
        assert!(HazardKind::Sword.is_deadly() && HazardKind::Arrow.is_deadly() && HazardKind::Spear.is_deadly());
    }

    #[test]
    fn track_drops_repeated_frames_and_fits_speed() {
        let mut track = Track::new(0.2);
        for i in 0..10 {
            let t = i as f64 * 0.01;
            let frame = (i / 2) as f64;
            track.push(Sample { t, x: 0.1 + frame * 0.01 });
        }
        assert_eq!(track.len(), 5);
        let line = track.line().expect("line");
        assert!((line.v - 0.5).abs() < 1e-9);
    }

    #[test]
    fn still_value_is_stored_again_after_the_gap() {
        let mut track = Track::new(0.5);
        assert!(track.push(Sample { t: 0.0, x: 0.3 }));
        assert!(!track.push(Sample { t: 0.02, x: 0.3 }));
        assert!(track.push(Sample { t: 0.06, x: 0.3 }));
        assert_eq!(track.line().expect("line").v, 0.0);
    }
}
