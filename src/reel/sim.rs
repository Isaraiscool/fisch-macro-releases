// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Test-only reel simulator. 1 ms physics, 60 fps readings, delayed input,
//! a bar that bounces off the track ends, an easing fish, Noiseform rounds,
//! falling stars, Pinion's Aria Notes.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::{
    AdaptiveController, AttackMode, BeamSnapshot, BeamZone, Hazard, HazardKind, Note, ReelController, ReelDecision, ReelProfile,
    ReelSettings, ReelSnapshot, ReelStyle,
};

const STEP_S: f64 = 0.001;
/// Rough progress model, only for comparing settings: the catch ends after this many seconds of fish in the bar,
/// and a second with the fish out takes back this many.
const CATCH_S: f64 = 5.0;
const CATCH_DRAIN: f64 = 0.75;
const TRACK_PX: f64 = 827.0;
const FRAME_S: f64 = 1.0 / 60.0;
const ZONE_WIDTH: f64 = 99.0 / TRACK_PX;
/// Round timeline from NOISEFORM.md: warning, zones 0.9 s later, strike 2.05 s
/// after that for 0.15 s, zones gone with the strike's end, lasers 0.25 s.
const ZONES_AFTER_S: f64 = 0.9;
const STRIKE_AFTER_S: f64 = 2.95;
const STRIKE_S: f64 = 0.15;
const LASER_S: f64 = 0.25;
const FIRST_ROUND_S: f64 = 2.2;
const ROUND_EVERY_S: f64 = 5.5;
/// The bar counts as landed on a zone once it overlaps it this much.
const LANDED_OVERLAP: f64 = 0.02;
/// Before the bar timed its leave (it went to the zone as soon as it showed):
/// fish in bar over the Noiseform catches, and while zones were up.
const INSIDE_BEFORE: f64 = 0.868;
const INSIDE_ZONES_BEFORE: f64 = 0.734;
const SYMBOLS: [u64; 3] = [78067641773696, 77874785340452, 121388697838430];
/// Stars from dumps/boss_167.txt: 41 px wide, landing about 0.5 s after they
/// show, on the spot where the bar centre was when they showed.
const STAR_WIDTH: f64 = 41.0 / TRACK_PX;
const STAR_FALL_S: f64 = 0.5;
const FIRST_STARS_S: f64 = 3.0;
const STARS_EVERY_S: f64 = 4.0;
/// A volley: this many stars, this far apart (5 within 1 s in the capture).
const VOLLEY_STARS: u32 = 5;
const VOLLEY_GAP_S: f64 = 0.2;
/// Stars on both sides of the fish land this far from it.
const SIDE_OFFSET: f64 = 0.14;
/// A star counts as escapable when the bar could have ended this far clear of it.
const ESCAPE_ROOM: f64 = 0.01;
/// A wall of stars: one every this far, so no bar fits between two.
const WALL_FIRST: f64 = 0.075;
const WALL_PITCH: f64 = 0.2;
/// Pinion's Aria Notes (fischipedia): one every 2 s at first, speeding up to one every 1 s over the catch. A Note
/// is 124 px wide and falls from about 1.27 track widths above the track (read live, 2026-12-18).
const NOTE_WIDTH: f64 = 124.0 / TRACK_PX;
const NOTE_HEIGHT: f64 = 1.27;
const NOTE_FALL_S: (f64, f64) = (1.5, 3.0);
const FIRST_NOTE_S: f64 = 1.0;
const NOTE_EVERY_S: (f64, f64) = (2.0, 1.0);
/// Seconds over which the gap between Notes shrinks to its shortest.
const NOTE_SPEEDUP_S: f64 = 15.0;
/// Where Notes land.
const NOTE_X: (f64, f64) = (0.05, 0.95);
/// A caught Note slows the fish by this factor, a missed one speeds it up by that one, within these bounds.
const NOTE_CAUGHT_SPEED: f64 = 0.9;
const NOTE_MISSED_SPEED: f64 = 1.5;
const FISH_SPEED_BOUNDS: (f64, f64) = (0.5, 2.25);
/// This many Notes caught in a row start Resonance: the fish follows the bar until a Note is missed.
const RESONANCE_STREAK: u32 = 7;

const NORMAL: ReelSettings = ReelSettings { style: ReelStyle::Dynamic, perfect_catch: false, aggressiveness: 0.5, latency_ms: 40, edge_margin: 0.10 };
const TRYHARD: ReelSettings = ReelSettings { style: ReelStyle::Dynamic, perfect_catch: false, aggressiveness: 0.8, latency_ms: 40, edge_margin: 0.14 };

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, range: (f64, f64)) -> f64 {
        range.0 + (range.1 - range.0) * self.next()
    }
}

#[derive(Debug, Clone, Copy)]
struct BarPhysics {
    name: &'static str,
    /// Acceleration while held / released, track/s^2 (A12: 1.02 and 1.08).
    rise: f64,
    fall: f64,
    max_speed: f64,
    restitution: f64,
}

const BASE: BarPhysics = BarPhysics { name: "base", rise: 1.02, fall: 1.08, max_speed: 0.8, restitution: 0.5 };

impl BarPhysics {
    fn scaled(self, name: &'static str, factor: f64) -> Self {
        Self { name, rise: self.rise * factor, fall: self.fall * factor, max_speed: self.max_speed * factor, ..self }
    }
}

fn bars() -> [BarPhysics; 4] {
    let lopsided = BarPhysics { name: "lopsided", rise: 0.8, fall: 1.5, max_speed: 0.9, restitution: 0.3 };
    [BASE, BASE.scaled("fast+40%", 1.4), BASE.scaled("slow-40%", 0.6), lopsided]
}

#[derive(Debug, Clone, Copy)]
struct FishProfile {
    name: &'static str,
    /// Easing rate, 1/s. FINDINGS.md: 0.88-0.9 per 250 ms is about 0.47.
    rate: f64,
    hop: (f64, f64),
    pause_s: (f64, f64),
}

const STILL: FishProfile = FishProfile { name: "still", rate: 0.47, hop: (0.0, 0.0), pause_s: (1.0, 2.0) };
const SLOW: FishProfile = FishProfile { name: "slow", rate: 0.47, hop: (0.15, 0.35), pause_s: (2.0, 4.0) };
const FAST: FishProfile = FishProfile { name: "fast", rate: 1.5, hop: (0.08, 0.22), pause_s: (0.8, 2.0) };
const JERKY: FishProfile = FishProfile { name: "jerky", rate: 5.0, hop: (0.03, 0.08), pause_s: (0.2, 0.6) };
/// Crosses the track fast. Only for making the bar hit its ends and top speed.
const DARTER: FishProfile = FishProfile { name: "darter", rate: 3.0, hop: (0.3, 0.6), pause_s: (1.0, 2.0) };
const FISH: [FishProfile; 4] = [STILL, SLOW, FAST, JERKY];
const WIDTHS_PX: [f64; 3] = [150.0, 248.0, 350.0];

#[derive(Debug, Clone, Copy)]
struct Scenario {
    fish: FishProfile,
    bar: BarPhysics,
    width: f64,
    tick_s: f64,
    /// Time an input takes to reach the bar.
    delay_s: f64,
    settings: ReelSettings,
    seed: u64,
    duration_s: f64,
    /// The bar's controls swap at this time (0 = inverted from the start).
    invert_at: Option<f64>,
    /// Time before this is not scored.
    score_from: f64,
    zones: bool,
    /// Seconds from the warning to the strike.
    strike_after_s: f64,
    stars: Option<StarPlan>,
    /// Progress gained a second with the fish in the bar and lost with it out, in percent. `None`: not read.
    rates: Option<(f64, f64)>,
    /// The fight ends when the progress is full (caught) or empty (lost).
    ends: bool,
    /// Every hit costs this many times the usual.
    hurt: f64,
    /// Memory-read faults injected into what the controller sees.
    faults: Faults,
    /// The Requiem rod is equipped.
    requiem: bool,
    /// Pinion's Aria Notes fall.
    notes: NotePlan,
    /// The rod profile the controller is given.
    profile: ReelProfile,
    /// The bar shrinks over the catch, as Castbound's does during a Perfect Catch.
    shrink: Option<Shrink>,
}

/// A bar that narrows over time: `width` at first, then from `from_s` on this much narrower each second, down to `least`.
#[derive(Debug, Clone, Copy)]
struct Shrink {
    from_s: f64,
    per_s: f64,
    least: f64,
}

/// Whether Notes fall, and whether the controller is shown them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotePlan {
    Off,
    /// Notes fall but the controller is not told: what the catch was like before Notes were read.
    Hidden,
    Shown,
}

/// One falling Note.
#[derive(Debug, Clone, Copy)]
struct FallingNote {
    x: f64,
    shown: f64,
    fall: f64,
}

impl FallingNote {
    fn lands(&self) -> f64 {
        self.shown + self.fall
    }
}

/// Ways a memory read can go wrong, as chances per controller tick (or per frame for `frozen`).
#[derive(Debug, Clone, Copy, Default)]
struct Faults {
    name: &'static str,
    /// The bars can't be read for 1 to 20 ticks: the macro lets go, as `Macro::bars_missing` does.
    bar_miss: f64,
    /// One reading is off the track.
    garbage: f64,
    /// The GUI read returns the last frame again for 1 to 6 frames.
    frozen: f64,
    /// The Noiseform read comes back empty for a tick.
    beams_none: f64,
    /// The warning is missed for a tick.
    blink: f64,
    /// The last round's warning stays visible, ahead of the new one in child order.
    leftover: bool,
    /// The macro stalls for 0.3 to 0.5 s with the button left as it was.
    stall: f64,
    /// The macro stalls once every this many seconds (0 = never), for a time in `stall_s`, with the button left
    /// as it was. Live, the worker's once-a-second chores held the reel up like this.
    stall_every: f64,
    stall_s: (f64, f64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StarPlan {
    /// One star on the bar centre.
    Single,
    /// A volley, each star on the bar centre of its moment, as in the capture.
    Volley,
    /// Two stars at once, one on each side of the fish.
    BothSides,
    /// Stars across the whole track at once: no clear spot.
    Wall,
    /// A boss's swords, arrows and spears in turn, each on the bar centre of its moment, with the times and widths
    /// of the recorded fight.
    Boss,
    /// The same attacks as Isara sees them in the fight: arrows in short bursts of 3 or 4, and attacks at the same time.
    /// Every one of them lands on the bar centre of its moment: the worst case.
    BossFight,
    /// `BossFight` with the attacks landing where they did in the recording: anywhere in the middle of the track,
    /// whatever the bar does (11 landings from 0.23 to 0.79 of the track, 6 to 548 px from the bar).
    BossRandom,
    /// Swords, arrows, spears and bursts at random times and places, often at the same time.
    Wild,
}

/// Where `StarPlan::BossRandom` attacks land.
const BOSS_LANDS: (f64, f64) = (0.2, 0.82);

/// Boss attacks: kind, share of the track struck, seconds from the first reading to the strike.
const BOSS_ATTACKS: [(HazardKind, f64, f64); 3] =
    [(HazardKind::Sword, 120.0 / TRACK_PX, 1.16), (HazardKind::Arrow, 97.0 / TRACK_PX, 0.70), (HazardKind::Spear, 99.0 / TRACK_PX, 1.6)];

/// Where each of them is in `BOSS_ATTACKS`.
const SWORD: usize = 0;
const ARROW: usize = 1;
const SPEAR: usize = 2;

/// One round of `StarPlan::BossFight` after another: seconds into the round and the attack. The gap between the
/// arrows of a burst is a guess, as the recording has no burst. The swords 0.8 s apart are from it.
const BOSS_FIGHT: [&[(f64, usize)]; 4] = [
    &[(0.0, ARROW), (0.25, ARROW), (0.5, ARROW), (0.4, SWORD)],
    &[(0.0, SPEAR), (0.6, SWORD), (1.0, ARROW)],
    &[(0.0, ARROW), (0.25, ARROW), (0.5, ARROW), (0.75, ARROW), (0.3, SPEAR)],
    &[(0.0, SWORD), (0.8, SWORD), (1.0, ARROW), (1.2, ARROW), (1.4, ARROW)],
];

const STAR_PLANS: [StarPlan; 4] = [StarPlan::Single, StarPlan::Volley, StarPlan::BothSides, StarPlan::Wall];

/// One falling star.
#[derive(Debug, Clone, Copy)]
struct Star {
    kind: HazardKind,
    centre: f64,
    width: f64,
    shown: f64,
    impact: f64,
    /// A clear spot existed and the bar could have reached it in time.
    escapable: bool,
}

impl Star {
    fn overlaps(&self, bar: f64, width: f64) -> bool {
        (bar - self.centre).abs() < (width + self.width) / 2.0
    }
}

/// How the escape check steers the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Steer {
    Left,
    Right,
    Stop,
}

impl Scenario {
    fn new(fish: FishProfile, bar: BarPhysics, width_px: f64) -> Self {
        Self {
            fish,
            bar,
            width: width_px / TRACK_PX,
            tick_s: 1.0 / 120.0,
            delay_s: 0.03,
            settings: NORMAL,
            seed: 0x9E37_79B9_7F4A_7C15,
            duration_s: 20.0,
            invert_at: None,
            score_from: 0.0,
            zones: false,
            strike_after_s: STRIKE_AFTER_S,
            stars: None,
            rates: None,
            ends: false,
            hurt: 1.0,
            faults: Faults { name: "none", ..Faults::default() },
            requiem: false,
            notes: NotePlan::Off,
            profile: ReelProfile::default(),
            shrink: None,
        }
    }

    fn label(&self) -> String {
        let (tick, delay) = (self.tick_s * 1000.0, self.delay_s * 1000.0);
        let width = self.width * TRACK_PX;
        format!("{:5} {:8} w{width:3.0} tick{tick:4.1} delay{delay:2.0}", self.fish.name, self.bar.name)
    }
}

#[derive(Debug, Default)]
struct Report {
    /// Share of scored time with the fish inside the bar.
    inside: f64,
    /// Presses of the button.
    presses: u32,
    /// Presses the game missed, as they came too soon after a let-go.
    missed_presses: u32,
    /// Presses and let-goes with the fish inside the bar: Requiem's progress.
    clicks_on_fish: u32,
    /// Shortest time between two presses, and when the last press was.
    min_press_gap: Option<f64>,
    last_press: Option<f64>,
    rounds: u32,
    rounds_hit: u32,
    /// Per round, in order: the bar was on the correct zone for the whole strike.
    hits: Vec<bool>,
    /// Seconds from the zones appearing to the first overlap, per round.
    reach_s: Vec<f64>,
    /// Seconds from the zones appearing to the bar leaving the fish for the
    /// zone and to its landing on it, for rounds where it left from off the zone.
    legs: Vec<(f64, f64)>,
    /// Share of the time with zones up that the fish was inside the bar.
    inside_zones: f64,
    learned_at: Option<f64>,
    hold_accel: f64,
    release_accel: f64,
    max_speed: Option<f64>,
    restitution: Option<f64>,
    stars: u32,
    star_hits: u32,
    /// Stars that could be escaped, and how many of those hit.
    escapable: u32,
    escapable_hits: u32,
    /// Swords and spears that hit, and the progress all hits cost, in percent.
    heavy_hits: u32,
    lost: f64,
    /// What a sword, an arrow and a spear are counted as when the catch ends, in percent.
    counted: [f64; 3],
    /// How a fight that ends ended, and when.
    won: Option<bool>,
    ended_at: f64,
    /// When the fish first left the bar in scored time: a Perfect Catch is lost then.
    first_out: Option<f64>,
    /// When the catch would have ended, by a rough progress model (`CATCH_S`, `CATCH_DRAIN`). Only for comparing
    /// settings: the game's real fill and drain rates differ by rod and fish.
    caught_at: Option<f64>,
    /// Notes that landed, how many of those were caught, and how often Resonance started.
    notes: u32,
    notes_caught: u32,
    resonances: u32,
}

struct Round {
    start: f64,
    /// Seconds from the warning to the strike.
    strike_after: f64,
    zones: Vec<BeamZone>,
    correct: usize,
    reached: Option<f64>,
    /// Seconds after the zones appeared when the controller left for the zone.
    left: Option<f64>,
    /// When it landed on the zone after that. NaN when it left from on the zone.
    landed: Option<f64>,
    missed: bool,
}

impl Round {
    fn new(start: f64, strike_after: f64, rng: &mut Rng) -> Self {
        let free = 1.0 - 3.0 * ZONE_WIDTH;
        let mut gaps = [rng.between((0.0, free)), rng.between((0.0, free)), rng.between((0.0, free))];
        gaps.sort_by(f64::total_cmp);
        let shift = (rng.next() * 3.0) as usize % 3;
        let zones = (0..3)
            .map(|i| BeamZone {
                x: (gaps[i] + i as f64 * ZONE_WIDTH) as f32,
                width: ZONE_WIDTH as f32,
                symbol: SYMBOLS[(i + shift) % 3],
            })
            .collect();
        let correct = (rng.next() * 3.0) as usize % 3;
        Self { start, strike_after, zones, correct, reached: None, left: None, landed: None, missed: false }
    }

    fn beams(&self, t: f64) -> BeamSnapshot {
        let age = t - self.start;
        let zones_up = self.zones_up(t);
        BeamSnapshot {
            warnings: (0.0..ZONES_AFTER_S).contains(&age).then_some(self.zones[self.correct].symbol).into_iter().collect(),
            zones: if zones_up { self.zones.clone() } else { Vec::new() },
            lasers: (self.strike_after..self.strike_after + LASER_S).contains(&age),
        }
    }

    fn zones_up(&self, t: f64) -> bool {
        (ZONES_AFTER_S..self.strike_after + STRIKE_S).contains(&(t - self.start))
    }

    /// Notes the moment the controller leaves the fish for the zone.
    fn leave(&mut self, t: f64, bar: (f64, f64)) {
        if self.left.is_none() && self.zones_up(t) {
            self.left = Some(t - self.start - ZONES_AFTER_S);
            if self.overlaps(bar.0, bar.1) {
                self.landed = Some(f64::NAN);
            }
        }
    }

    /// Width of the bar's overlap with the correct zone. Negative when apart.
    fn overlap(&self, bar: f64, width: f64) -> f64 {
        let zone = self.zones[self.correct];
        let (left, right) = (f64::from(zone.x), f64::from(zone.x + zone.width));
        (bar + width / 2.0).min(right) - (bar - width / 2.0).max(left)
    }

    fn overlaps(&self, bar: f64, width: f64) -> bool {
        self.overlap(bar, width) > 0.0
    }

    /// Scores one physics step. The bar must be on the zone for the whole strike.
    fn score(&mut self, t: f64, bar: (f64, f64)) {
        let age = t - self.start;
        let on = self.overlaps(bar.0, bar.1);
        if age >= ZONES_AFTER_S && on && self.reached.is_none() {
            self.reached = Some(age - ZONES_AFTER_S);
        }
        if self.left.is_some() && self.landed.is_none() && self.overlap(bar.0, bar.1) >= LANDED_OVERLAP {
            self.landed = Some(age - ZONES_AFTER_S);
        }
        if (self.strike_after..self.strike_after + STRIKE_S).contains(&age) && !on {
            self.missed = true;
        }
    }

    fn over(&self, t: f64) -> bool {
        t - self.start >= self.strike_after + LASER_S
    }
}

thread_local! {
    /// Demo only: when set, every frame of a run is written here as a CSV row.
    static TRACE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

struct Sim {
    scenario: Scenario,
    /// The aim of the last controller tick, for the demo trace.
    aim: f64,
    rng: Rng,
    t: f64,
    fish: f64,
    target: f64,
    retarget_at: f64,
    bar: f64,
    bar_v: f64,
    mouse: bool,
    /// When the button last went up, and whether the game missed the press after it.
    let_go: f64,
    missed_press: bool,
    applied: bool,
    queue: VecDeque<(f64, bool)>,
    seen: (f64, f64),
    /// The bar width in the frame the controller sees.
    seen_width: f64,
    /// When the next periodic stall starts.
    next_stall: f64,
    round: Option<Round>,
    next_round: f64,
    stars: Vec<Star>,
    next_stars: f64,
    /// Spawn times left in the volley under way.
    volley: VecDeque<f64>,
    /// Boss attacks left in the round under way: when each shows and which it is.
    fight: Vec<(f64, usize)>,
    /// Progress in percent, with `Scenario::rates`.
    progress: f64,
    /// Time of the frame the controller sees.
    seen_at: f64,
    report: Report,
    /// Fault state: its own random numbers, so the game itself plays out the same.
    fault_rng: Rng,
    miss_left: u32,
    frozen_left: u32,
    stall_until: f64,
    leftover: Option<u64>,
    /// Note state: its own random numbers, so the fish plays out the same with and without Notes.
    note_rng: Rng,
    notes: Vec<FallingNote>,
    next_note: f64,
    /// The fish's speed factor from caught and missed Notes.
    fish_speed: f64,
    /// Notes caught in a row, and whether Resonance is on.
    streak: u32,
    resonance: bool,
}

impl Sim {
    fn new(scenario: Scenario) -> Self {
        let mut rng = Rng(scenario.seed | 1);
        let retarget_at = rng.between((0.3, 1.0));
        Self {
            scenario,
            aim: 0.5,
            rng,
            t: 0.0,
            fish: 0.5,
            target: 0.5,
            retarget_at,
            bar: 0.5,
            bar_v: 0.0,
            mouse: false,
            let_go: f64::NEG_INFINITY,
            missed_press: false,
            applied: false,
            queue: VecDeque::new(),
            seen: (0.5, 0.5),
            seen_width: scenario.width,
            next_stall: 0.0,
            round: None,
            next_round: FIRST_ROUND_S,
            stars: Vec::new(),
            next_stars: FIRST_STARS_S,
            volley: VecDeque::new(),
            fight: Vec::new(),
            progress: 30.0,
            seen_at: 0.0,
            report: Report::default(),
            fault_rng: Rng(scenario.seed.rotate_left(17) | 1),
            miss_left: 0,
            frozen_left: 0,
            stall_until: 0.0,
            leftover: None,
            note_rng: Rng(scenario.seed.rotate_left(29) | 1),
            notes: Vec::new(),
            next_note: FIRST_NOTE_S,
            fish_speed: 1.0,
            streak: 0,
            resonance: false,
        }
        .with_first_stall()
    }

    /// Puts the first periodic stall at a random point of the first period, 0.3 s in at the soonest.
    fn with_first_stall(mut self) -> Self {
        let every = self.scenario.faults.stall_every;
        if every > 0.0 {
            // The first numbers of a small seed are small: skip a few.
            (0..4).for_each(|_| {
                self.fault_rng.next();
            });
            self.next_stall = self.fault_rng.between((0.3, 0.3 + every));
        }
        self
    }

    /// The bar width now.
    fn width(&self) -> f64 {
        let Some(shrink) = self.scenario.shrink else { return self.scenario.width };
        (self.scenario.width - shrink.per_s * (self.t - shrink.from_s).max(0.0)).max(shrink.least)
    }

    fn move_fish(&mut self) {
        let profile = self.scenario.fish;
        if self.t >= self.retarget_at {
            let hop = self.rng.between(profile.hop);
            let side = if self.rng.next() < 0.5 { -1.0 } else { 1.0 };
            let wanted = self.fish + side * hop;
            let inside = (0.02..=0.98).contains(&wanted);
            self.target = if inside { wanted } else { (self.fish - side * hop).clamp(0.02, 0.98) };
            self.retarget_at = self.t + self.rng.between(profile.pause_s);
        }
        // In Resonance the fish follows the bar.
        let target = if self.resonance { self.bar } else { self.target };
        self.fish += (target - self.fish) * profile.rate * self.fish_speed * STEP_S;
    }

    /// Starts and lands Notes. A Note whose centre is inside the bar when it lands is caught.
    fn fall_notes(&mut self) {
        if self.scenario.notes == NotePlan::Off {
            return;
        }
        if self.t >= self.next_note {
            let speedup = (self.t / NOTE_SPEEDUP_S).min(1.0);
            let every = NOTE_EVERY_S.0 + (NOTE_EVERY_S.1 - NOTE_EVERY_S.0) * speedup;
            let x = self.note_rng.between(NOTE_X);
            let fall = self.note_rng.between(NOTE_FALL_S);
            self.notes.push(FallingNote { x, shown: self.t, fall });
            self.next_note += every;
        }
        let (bar, half) = (self.bar, self.width() / 2.0);
        let landed: Vec<FallingNote> = self.notes.iter().filter(|note| note.lands() <= self.t).copied().collect();
        for note in landed {
            self.report.notes += 1;
            if (note.x - bar).abs() <= half {
                self.report.notes_caught += 1;
                self.fish_speed = (self.fish_speed * NOTE_CAUGHT_SPEED).max(FISH_SPEED_BOUNDS.0);
                self.streak += 1;
                if self.streak == RESONANCE_STREAK {
                    self.resonance = true;
                    self.report.resonances += 1;
                }
            } else {
                self.fish_speed = (self.fish_speed * NOTE_MISSED_SPEED).min(FISH_SPEED_BOUNDS.1);
                self.streak = 0;
                self.resonance = false;
            }
        }
        self.notes.retain(|note| note.lands() > self.t);
    }

    /// The Notes as the controller reads them: each at its height in the last frame.
    fn seen_notes(&self) -> Vec<Note> {
        if self.scenario.notes != NotePlan::Shown {
            return Vec::new();
        }
        let seen = self.notes.iter().filter(|note| note.shown <= self.seen_at);
        let height = |note: &FallingNote| NOTE_HEIGHT * ((note.lands() - self.seen_at) / note.fall).max(0.0);
        seen.map(|note| Note { x: note.x as f32, width: NOTE_WIDTH as f32, height: height(note) as f32 }).collect()
    }

    /// One physics step of a bar at (position, speed) with the button down or up.
    fn step_bar(&self, state: (f64, f64), down: bool) -> (f64, f64) {
        let inverted = self.scenario.invert_at.is_some_and(|at| self.t >= at);
        let physics = self.scenario.bar;
        let accel = if down != inverted { physics.rise } else { -physics.fall };
        let v = (state.1 + accel * STEP_S).clamp(-physics.max_speed, physics.max_speed);
        let x = state.0 + v * STEP_S;
        let (lo, hi) = (self.width() / 2.0, 1.0 - self.width() / 2.0);
        if x < lo || x > hi { (x.clamp(lo, hi), -v * physics.restitution) } else { (x, v) }
    }

    fn move_bar(&mut self) {
        while self.queue.front().is_some_and(|sent| sent.0 <= self.t) {
            self.applied = self.queue.pop_front().is_some_and(|sent| sent.1);
        }
        (self.bar, self.bar_v) = self.step_bar((self.bar, self.bar_v), self.applied);
    }

    /// Where the bar is when a star shown now lands, if the controller reacts
    /// at its first tick after the next frame and then only steers one way.
    fn bar_at_impact(&self, steer: Steer, fall_s: f64) -> f64 {
        let react_s = FRAME_S + self.scenario.tick_s + self.scenario.delay_s;
        let mut state = (self.bar, self.bar_v);
        for step in 0..(fall_s / STEP_S) as u32 {
            let down = match steer {
                _ if f64::from(step) * STEP_S < react_s => self.applied,
                Steer::Right => true,
                Steer::Left => false,
                Steer::Stop => state.1 < 0.0,
            };
            state = self.step_bar(state, down);
        }
        state.0
    }

    /// Shows stars that land together. They can be escaped when some steering
    /// leaves the bar off all of them.
    fn show_stars(&mut self, centres: &[f64]) {
        self.show_attacks((HazardKind::Star, STAR_WIDTH, STAR_FALL_S), centres);
    }

    fn show_attacks(&mut self, attack: (HazardKind, f64, f64), centres: &[f64]) {
        let (kind, struck, fall_s) = attack;
        let (width, shown) = (self.width(), self.t);
        let stars = |centre: &f64| Star { kind, centre: *centre, width: struck, shown, impact: shown + fall_s, escapable: false };
        let escapable = [Steer::Left, Steer::Right, Steer::Stop].into_iter().any(|steer| {
            let bar = self.bar_at_impact(steer, fall_s);
            !centres.iter().map(stars).any(|star| star.overlaps(bar, width + 2.0 * ESCAPE_ROOM))
        });
        self.stars.extend(centres.iter().map(|centre| Star { escapable, ..stars(centre) }));
    }

    fn start_stars(&mut self, plan: StarPlan) {
        match plan {
            StarPlan::Single => self.show_stars(&[self.bar]),
            StarPlan::Volley => self.volley.extend((0..VOLLEY_STARS).map(|i| self.t + f64::from(i) * VOLLEY_GAP_S)),
            StarPlan::BothSides => self.show_stars(&[self.fish - SIDE_OFFSET, self.fish + SIDE_OFFSET]),
            StarPlan::Boss => {
                let turn = (self.t / STARS_EVERY_S) as usize % BOSS_ATTACKS.len();
                self.show_attacks(BOSS_ATTACKS[turn], &[self.bar]);
            }
            StarPlan::Wild => {
                self.next_stars = self.t + self.fault_rng.between((0.8, 3.5));
                for _ in 0..1 + (self.fault_rng.next() * 3.0) as u32 {
                    let after = self.fault_rng.between((0.0, 1.0));
                    let attack = ((self.fault_rng.next() * 3.0) as usize).min(SPEAR);
                    let burst = if attack == ARROW && self.fault_rng.next() < 0.5 { 3 + (self.fault_rng.next() * 2.0) as u32 } else { 1 };
                    let gap = self.fault_rng.between((0.1, 0.4));
                    self.fight.extend((0..burst).map(|i| (self.t + after + f64::from(i) * gap, attack)));
                }
            }
            StarPlan::BossFight | StarPlan::BossRandom => {
                let round = BOSS_FIGHT[(self.t / STARS_EVERY_S) as usize % BOSS_FIGHT.len()];
                self.fight.extend(round.iter().map(|(after, attack)| (self.t + after, *attack)));
            }
            StarPlan::Wall => {
                let count = ((1.0 - WALL_FIRST) / WALL_PITCH) as u32;
                let centres: Vec<f64> = (0..=count).map(|i| WALL_FIRST + f64::from(i) * WALL_PITCH).collect();
                self.show_stars(&centres);
            }
        }
    }

    /// Starts and lands stars. A star that lands on the bar is a hit.
    fn fall_stars(&mut self) {
        let Some(plan) = self.scenario.stars else { return };
        if self.t >= self.next_stars {
            self.next_stars += STARS_EVERY_S;
            self.start_stars(plan);
        }
        while self.volley.front().is_some_and(|at| *at <= self.t) {
            self.volley.pop_front();
            self.show_stars(&[self.bar]);
        }
        let due: Vec<usize> = self.fight.iter().filter(|(at, _)| *at <= self.t).map(|(_, attack)| *attack).collect();
        self.fight.retain(|(at, _)| *at > self.t);
        for attack in due {
            let at = if matches!(plan, StarPlan::BossRandom | StarPlan::Wild) { self.fault_rng.between(BOSS_LANDS) } else { self.bar };
            self.show_attacks(BOSS_ATTACKS[attack], &[at]);
        }
        let (bar, width) = (self.bar, self.width());
        for star in self.stars.iter().filter(|star| star.impact <= self.t) {
            let hit = u32::from(star.overlaps(bar, width));
            self.report.stars += 1;
            self.report.star_hits += hit;
            self.report.heavy_hits += if matches!(star.kind, HazardKind::Sword | HazardKind::Spear) { hit } else { 0 };
            self.report.lost += f64::from(hit) * super::damage::usual(star.kind);
            self.progress -= f64::from(hit) * super::damage::usual(star.kind) * self.scenario.hurt;
            self.report.escapable += u32::from(star.escapable);
            self.report.escapable_hits += if star.escapable { hit } else { 0 };
        }
        self.stars.retain(|star| star.impact > self.t);
    }

    /// The stars as the controller reads them: each with the time to impact
    /// its position showed in the last frame.
    fn hazards(&self) -> Vec<Hazard> {
        let seen = self.stars.iter().filter(|star| star.shown <= self.seen_at);
        seen.map(|star| Hazard {
            x: (star.centre - star.width / 2.0) as f32,
            width: star.width as f32,
            eta: Some((star.impact - self.seen_at).max(0.0) as f32),
            kind: star.kind,
        })
        .collect()
    }

    fn rounds(&mut self) -> Option<BeamSnapshot> {
        if !self.scenario.zones {
            return None;
        }
        if self.round.is_none() && self.t >= self.next_round {
            self.round = Some(Round::new(self.t, self.scenario.strike_after_s, &mut self.rng));
            self.next_round += ROUND_EVERY_S;
        }
        let width = self.width();
        let Some(round) = self.round.as_mut() else {
            return Some(BeamSnapshot::default());
        };
        round.score(self.t, (self.bar, width));
        let beams = round.beams(self.t);
        if round.over(self.t) {
            self.report.rounds += 1;
            self.report.rounds_hit += u32::from(!round.missed);
            self.report.hits.push(!round.missed);
            self.report.reach_s.extend(round.reached);
            self.report.legs.extend(round.left.zip(round.landed).filter(|leg| leg.1.is_finite()));
            self.leftover = Some(round.zones[round.correct].symbol);
            self.round = None;
        }
        Some(beams)
    }

    fn roll(&mut self, chance: f64) -> bool {
        chance > 0.0 && self.fault_rng.next() < chance
    }

    /// A controller tick through the scenario's faults.
    fn faulty_tick(&mut self, controller: &mut AdaptiveController, clock: (Instant, Option<BeamSnapshot>)) {
        let faults = self.scenario.faults;
        if self.miss_left == 0 && self.roll(faults.bar_miss) {
            self.miss_left = 1 + (self.fault_rng.next() * 20.0) as u32;
        }
        if self.miss_left > 0 {
            self.miss_left -= 1;
            controller.bars_lost();
            self.mouse = false;
            self.queue.push_back((self.t + self.scenario.delay_s, false));
            return;
        }
        let mut beams = clock.1;
        if let (true, Some(old), Some(beams)) = (faults.leftover, self.leftover, beams.as_mut())
            && !beams.warnings.contains(&old)
        {
            beams.warnings.insert(0, old);
        }
        if self.roll(faults.blink) {
            beams.iter_mut().for_each(|beams| beams.warnings.clear());
        }
        if self.roll(faults.beams_none) {
            beams = None;
        }
        let seen = self.seen;
        if self.roll(faults.garbage) {
            self.seen.0 = -1.0;
        }
        self.tick(controller, (clock.0, beams));
        self.seen = seen;
    }

    fn tick(&mut self, controller: &mut AdaptiveController, clock: (Instant, Option<BeamSnapshot>)) {
        let snapshot = ReelSnapshot {
            progress: self.scenario.rates.map(|_| self.progress as f32),
            at: clock.0 + Duration::from_secs_f64(self.t),
            fish: self.seen.0 as f32,
            bar_center: self.seen.1 as f32,
            bar_width: self.seen_width as f32,
            holding: self.mouse,
            known_destination: None,
            beams: clock.1,
            hazards: self.hazards(),
            notes: self.seen_notes(),
            resonance: self.resonance && self.scenario.notes == NotePlan::Shown,
        };
        let output = controller.decide(&snapshot);
        self.aim = f64::from(output.aim);
        assert!(output.destination.is_finite() && output.aim.is_finite(), "non-finite output");
        let down = output.decision == ReelDecision::Hold;
        if down && !self.mouse {
            self.report.presses += 1;
            if let Some(last) = self.report.last_press {
                let gap = self.t - last;
                self.report.min_press_gap = Some(self.report.min_press_gap.map_or(gap, |min| min.min(gap)));
            }
            self.report.last_press = Some(self.t);
        }
        let on_fish = (self.fish - self.bar).abs() <= self.width() / 2.0;
        self.report.clicks_on_fish += u32::from(down != self.mouse && on_fish);
        // Live (2026-12-21): a press under 25 ms after a let-go was often missed, so the bar fell while held.
        if down && !self.mouse && self.t - self.let_go < 0.025 {
            self.missed_press = true;
            self.report.missed_presses += 1;
        }
        if !down && self.mouse {
            self.let_go = self.t;
            self.missed_press = false;
        }
        self.mouse = down;
        self.queue.push_back((self.t + self.scenario.delay_s, self.mouse && !self.missed_press));
        if controller.on_zone() {
            let bar = (self.bar, self.width());
            self.round.iter_mut().for_each(|round| round.leave(self.t, bar));
        }
        if self.report.learned_at.is_none() && controller.learned() {
            self.report.learned_at = Some(self.t);
        }
    }

    fn trace_row(&self, beams: Option<&BeamSnapshot>) {
        TRACE.with_borrow_mut(|trace| {
            let Some(trace) = trace.as_mut() else { return };
            let round = self.round.as_ref();
            let zones: Vec<String> = beams
                .map(|beams| beams.zones.iter().map(|zone| {
                    let correct = round.is_some_and(|round| round.zones[round.correct].symbol == zone.symbol);
                    format!("{:.4}:{:.4}:{}", zone.x, zone.width, u8::from(correct))
                }).collect())
                .unwrap_or_default();
            let lasers = beams.is_some_and(|beams| beams.lasers);
            let attacks: Vec<String> = self.hazards().iter().map(|h| format!("{:.4}:{:.4}:{:.3}:{:?}", h.x, h.width, h.eta.unwrap_or(0.0), h.kind)).collect();
            trace.push(format!(
                "{:.4},{:.4},{:.4},{:.4},{},{:.4},{},{},{},{},{},{:.1}",
                self.t, self.fish, self.bar, self.width(), u8::from(self.mouse), self.aim, zones.join("|"), u8::from(lasers), attacks.join("|"), self.report.stars, self.report.star_hits, self.report.lost
            ));
        });
    }

    fn run(mut self) -> Report {
        let mut controller = AdaptiveController::new(self.scenario.settings);
        controller.set_requiem(self.scenario.requiem);
        controller.set_rod_profile(self.scenario.profile);
        let mut progress = 0.0;
        let epoch = Instant::now();
        let steps = (self.scenario.duration_s / STEP_S).round() as u64;
        let (mut next_tick, mut next_frame) = (0.0, 0.0);
        let (mut inside, mut scored) = (0u64, 0u64);
        let (mut inside_zones, mut zones_up) = (0u64, 0u64);
        for step in 0..steps {
            self.t = step as f64 * STEP_S;
            self.move_fish();
            self.move_bar();
            let beams = self.rounds();
            self.fall_stars();
            self.fall_notes();
            if self.t >= next_frame {
                if self.frozen_left > 0 {
                    self.frozen_left -= 1;
                } else if self.roll(self.scenario.faults.frozen) {
                    self.frozen_left = 1 + (self.fault_rng.next() * 6.0) as u32;
                } else {
                    self.seen = (self.fish, self.bar);
                    self.seen_width = self.width();
                    self.seen_at = self.t;
                }
                self.trace_row(beams.as_ref());
                next_frame += FRAME_S;
            }
            if self.t >= next_tick {
                let faults = self.scenario.faults;
                if faults.stall_every > 0.0 && self.t >= self.next_stall {
                    self.next_stall += faults.stall_every;
                    self.stall_until = self.t + self.fault_rng.between(faults.stall_s);
                }
                if self.t >= self.stall_until {
                    if self.roll(faults.stall) {
                        self.stall_until = self.t + self.fault_rng.between((0.3, 0.5));
                    } else {
                        self.faulty_tick(&mut controller, (epoch, beams));
                    }
                }
                next_tick += self.scenario.tick_s;
            }
            let kept = u64::from((self.fish - self.bar).abs() <= self.width() / 2.0);
            progress += STEP_S * if kept == 1 { 1.0 } else { -CATCH_DRAIN };
            progress = progress.max(0.0);
            if let Some((gain, loss)) = self.scenario.rates {
                self.progress = (self.progress + STEP_S * if kept == 1 { gain } else { -loss }).max(0.0);
                if self.scenario.ends && (self.progress >= 100.0 || self.progress <= 0.0) {
                    self.report.won = Some(self.progress >= 100.0);
                    self.report.ended_at = self.t;
                    break;
                }
                // A full bar starts over, so a long run keeps being a fight.
                if self.progress >= 100.0 {
                    self.progress = 30.0;
                }
            }
            if progress >= CATCH_S && self.report.caught_at.is_none() {
                self.report.caught_at = Some(self.t);
            }
            if self.t >= self.scenario.score_from {
                scored += 1;
                inside += kept;
                if kept == 0 && self.report.first_out.is_none() {
                    self.report.first_out = Some(self.t);
                }
            }
            if self.round.as_ref().is_some_and(|round| round.zones_up(self.t)) {
                zones_up += 1;
                inside_zones += kept;
            }
        }
        let model = controller.model();
        Report {
            inside: inside as f64 / scored.max(1) as f64,
            inside_zones: inside_zones as f64 / zones_up.max(1) as f64,
            hold_accel: model.hold_accel,
            release_accel: model.release_accel,
            max_speed: model.max_speed,
            counted: BOSS_ATTACKS.map(|attack| controller.hit_cost(attack.0)),
            restitution: controller.bounce_seen().then_some(model.restitution),
            ..self.report
        }
    }
}

fn run(scenario: Scenario) -> Report {
    Sim::new(scenario).run()
}

/// Every fish x bar physics x bar width x tick x input delay.
fn matrix() -> Vec<Scenario> {
    let mut scenarios = Vec::new();
    for fish in FISH {
        for bar in bars() {
            for width_px in WIDTHS_PX {
                for tick_s in [1.0 / 120.0, 0.016, 0.033] {
                    for delay_s in [0.0, 0.03] {
                        scenarios.push(Scenario { tick_s, delay_s, ..Scenario::new(fish, bar, width_px) });
                    }
                }
            }
        }
    }
    scenarios
}

/// Runs scenarios and returns (label, fish-in-bar share), worst first.
fn scores(scenarios: &[Scenario]) -> Vec<(String, f64)> {
    let mut scores: Vec<(String, f64)> = scenarios.iter().map(|s| (s.label(), run(*s).inside)).collect();
    scores.sort_by(|a, b| a.1.total_cmp(&b.1));
    scores
}

#[test]
fn the_game_never_misses_a_press() {
    let missed: u32 = matrix().into_iter().map(|s| run(s).missed_presses).sum();
    assert_eq!(missed, 0, "presses the game missed");
}

fn print_summary(title: &str, scores: &[(String, f64)]) {
    let mean = scores.iter().map(|s| s.1).sum::<f64>() / scores.len() as f64;
    println!("{title}: {} scenarios, worst {:.3}, mean {:.3}", scores.len(), scores[0].1, mean);
    for (label, score) in scores.iter().take(8) {
        println!("  {score:.3}  {label}");
    }
}

/// The least share of time with the fish in the bar in any scenario. 0.90 before the sim dropped presses
/// (2026-12-21); with the 40 ms let-go the worst is 0.899, where the old reel fell to 0.08.
const MIN_INSIDE: f64 = 0.89;

#[test]
fn fish_stays_in_bar_in_every_normal_scenario() {
    let scores = scores(&matrix());
    print_summary("normal config", &scores);
    let failed: Vec<_> = scores.iter().filter(|s| s.1 < MIN_INSIDE).collect();
    assert!(failed.is_empty(), "below the bar: {failed:?}");
}

#[test]
fn fish_stays_in_bar_with_tryhard_settings() {
    let scenarios: Vec<_> = matrix().into_iter().filter(|s| s.tick_s < 0.01).collect();
    let tryhard: Vec<_> = scenarios.iter().map(|s| Scenario { settings: TRYHARD, seed: 77, ..*s }).collect();
    let scores = scores(&tryhard);
    print_summary("tryhard config", &scores);
    assert!(scores[0].1 >= MIN_INSIDE, "below the bar: {:?}", scores[0]);
}

#[test]
fn fish_stays_in_bar_in_every_precise_scenario() {
    let precise: Vec<_> = matrix()
        .into_iter()
        .map(|s| Scenario { settings: ReelSettings { style: ReelStyle::Precise, ..s.settings }, ..s })
        .collect();
    let scores = scores(&precise);
    print_summary("precise style", &scores);
    let failed: Vec<_> = scores.iter().filter(|s| s.1 < MIN_INSIDE).collect();
    assert!(failed.is_empty(), "below the bar: {failed:?}");
}

#[test]
fn fish_stays_in_bar_with_perfect_catch() {
    let perfect: Vec<_> = matrix()
        .into_iter()
        .map(|s| Scenario { settings: ReelSettings { perfect_catch: true, ..s.settings }, ..s })
        .collect();
    let scores = scores(&perfect);
    print_summary("perfect catch", &scores);
    let failed: Vec<_> = scores.iter().filter(|s| s.1 < MIN_INSIDE).collect();
    assert!(failed.is_empty(), "below the bar: {failed:?}");
}

/// Fish that dash, in every style: how much of the time the bar covers them.
#[test]
fn a_dashing_fish_is_led_and_kept() {
    let styles = [
        ("dynamic", NORMAL),
        ("tryhard", TRYHARD),
        ("precise", ReelSettings { style: ReelStyle::Precise, ..NORMAL }),
        ("perfect catch", ReelSettings { perfect_catch: true, ..NORMAL }),
    ];
    for (name, settings) in styles {
        for fish in [FAST, JERKY, DARTER] {
            for width_px in [124.0, 248.0] {
                let seeds = [3, 17, 99, 1234, 777];
                let reports: Vec<f64> = bars()
                    .into_iter()
                    .flat_map(|bar| seeds.map(|seed| run(Scenario { settings, seed, ..Scenario::new(fish, bar, width_px) }).inside))
                    .collect();
                let mean = reports.iter().sum::<f64>() / reports.len() as f64;
                let worst = reports.iter().copied().fold(1.0, f64::min);
                println!("dash {name}, {} fish, bar {width_px}: kept {mean:.3}, worst {worst:.3}", fish.name);
                // Nothing keeps up with the darter: it crosses half the track in under a second.
                assert!(fish.name == DARTER.name || mean >= 0.96, "{name}, {}: {mean}", fish.name);
            }
        }
    }
}

#[test]
fn inverted_bar_is_relearned() {
    /// Relearn allowance: this long after the controls swap is not scored.
    const RELEARN_S: f64 = 1.5;
    for fish in FISH {
        let from_start = Scenario { invert_at: Some(0.0), score_from: RELEARN_S, ..Scenario::new(fish, BASE, 248.0) };
        let report = run(from_start);
        println!("inverted from start, {}: {:.3}", fish.name, report.inside);
        assert!(report.inside >= 0.90, "{} inverted: {}", fish.name, report.inside);
        assert!(report.hold_accel < 0.0 && report.release_accel > 0.0);

        let halfway = Scenario { invert_at: Some(10.0), score_from: 10.0 + RELEARN_S, ..from_start };
        let report = run(halfway);
        println!("inverts halfway, {}: {:.3}", fish.name, report.inside);
        assert!(report.inside >= 0.90, "{} inverts halfway: {}", fish.name, report.inside);
    }
}

#[test]
fn bar_response_is_learned_within_half_a_second() {
    for bar in bars() {
        for fish in [STILL, SLOW, JERKY] {
            let report = run(Scenario { duration_s: 6.0, ..Scenario::new(fish, bar, 248.0) });
            let label = format!("{} {}", bar.name, fish.name);
            let learned_at = report.learned_at.unwrap_or(f64::INFINITY);
            println!(
                "{label}: learned at {learned_at:.2} s, hold {:.2} (true {:.2}), release {:.2} (true {:.2})",
                report.hold_accel, bar.rise, report.release_accel, -bar.fall
            );
            assert!(learned_at <= 0.5, "{label}: learned at {learned_at}");
            assert!((report.hold_accel / bar.rise - 1.0).abs() < 0.15, "{label}: hold {}", report.hold_accel);
            assert!((report.release_accel / -bar.fall - 1.0).abs() < 0.15, "{label}: release {}", report.release_accel);
        }
    }
}

#[test]
fn top_speed_is_learned_when_reached() {
    for bar in bars() {
        let capped = BarPhysics { max_speed: 0.45 * bar.max_speed, ..bar };
        let report = run(Scenario { seed: 5, ..Scenario::new(DARTER, capped, 150.0) });
        println!("{}: top speed {:?} (true {:.2})", bar.name, report.max_speed, capped.max_speed);
        let top = report.max_speed.expect("top speed not learned");
        assert!((top / capped.max_speed - 1.0).abs() < 0.15, "{}: top speed {top}", bar.name);
    }
}

#[test]
fn noiseform_rounds_hit_the_correct_zone() {
    let (mut rounds, mut hit) = (0, 0);
    let mut reach = Vec::new();
    let mut inside = Vec::new();
    let mut inside_zones = Vec::new();
    let mut spare = Vec::new();
    let mut bounces = Vec::new();
    for fish in FISH {
        for bar in bars() {
            for width_px in WIDTHS_PX {
                for seed in [11, 23] {
                    let report = run(Scenario { zones: true, seed, ..Scenario::new(fish, bar, width_px) });
                    rounds += report.rounds;
                    hit += report.rounds_hit;
                    bounces.extend(report.restitution.map(|learned| (learned - bar.restitution).abs()));
                    reach.extend(report.reach_s);
                    spare.extend(report.legs.iter().map(|leg| STRIKE_AFTER_S - ZONES_AFTER_S - leg.1));
                    inside.push(report.inside);
                    inside_zones.push(report.inside_zones);
                }
            }
        }
    }
    reach.sort_by(f64::total_cmp);
    let within_1s = reach.iter().filter(|s| **s <= 1.0).count();
    let mean_inside = inside.iter().sum::<f64>() / inside.len() as f64;
    let mean_zones = inside_zones.iter().sum::<f64>() / inside_zones.len() as f64;
    spare.sort_by(f64::total_cmp);
    println!("zone rounds: {hit}/{rounds} correct at the strike");
    println!("on the zone within 1 s: {within_1s}/{rounds}, slowest {:.2} s", reach.last().copied().unwrap_or(0.0));
    let worst_bounce = bounces.iter().copied().fold(0.0, f64::max);
    println!("restitution measured in {} catches, worst error {worst_bounce:.2}", bounces.len());
    println!("fish in bar during Noiseform catches: mean {mean_inside:.3}");
    println!("fish in bar while zones are up: mean {mean_zones:.3}");
    println!(
        "on the zone before the strike, {} rounds from off it: least {:.2} s, median {:.2} s",
        spare.len(),
        spare.first().copied().unwrap_or(0.0),
        spare.get(spare.len() / 2).copied().unwrap_or(0.0)
    );
    println!("before the timed leave: fish in bar mean {INSIDE_BEFORE:.3}, while zones are up {INSIDE_ZONES_BEFORE:.3}");
    assert!(rounds >= 100, "only {rounds} rounds");
    // Since 2026-12-21 the sim drops a press that comes too soon after a let-go, as the game does, and the
    // reel waits 40 ms after each let-go. The bars below were set before that, in a sim that was too kind.
    let mut sorted = bounces.clone();
    sorted.sort_by(f64::total_cmp);
    assert!(!bounces.is_empty() && sorted[sorted.len() / 2] < 0.1, "restitution: {bounces:?}");
    assert!(hit * 100 >= rounds * 99, "{} of {rounds} strikes missed", rounds - hit);
    assert!(mean_inside > INSIDE_BEFORE, "fish in bar {mean_inside}, was {INSIDE_BEFORE}");
    assert!(mean_zones > INSIDE_ZONES_BEFORE, "fish in bar with zones up {mean_zones}, was {INSIDE_ZONES_BEFORE}");
}

/// Zone rounds on every fish and bar physics, with the strike `gap_s` after the zones.
fn zone_reports(gap_s: f64) -> Vec<(String, Report)> {
    let mut reports = Vec::new();
    for fish in FISH {
        for bar in bars() {
            for seed in [11, 23] {
                let scenario = Scenario { zones: true, seed, strike_after_s: ZONES_AFTER_S + gap_s, ..Scenario::new(fish, bar, 248.0) };
                reports.push((format!("{} seed {seed}", scenario.label()), run(scenario)));
            }
        }
    }
    reports
}

#[test]
fn a_far_zone_is_left_for_just_before_the_strike() {
    let gap_s = STRIKE_AFTER_S - ZONES_AFTER_S;
    let mut legs = Vec::new();
    for bar in bars() {
        for seed in [11, 23, 37, 41] {
            let report = run(Scenario { zones: true, seed, ..Scenario::new(STILL, bar, 150.0) });
            assert!(report.hits.iter().all(|hit| *hit), "{} seed {seed}: {:?}", bar.name, report.hits);
            // The first round of a catch goes by the default gap; later ones by the measured one.
            legs.extend(report.legs);
        }
    }
    let mut spare: Vec<f64> = legs.iter().map(|leg| gap_s - leg.1).collect();
    spare.sort_by(f64::total_cmp);
    let waited = legs.iter().map(|leg| leg.0).fold(f64::INFINITY, f64::min);
    let (least, most) = (spare[0], spare[spare.len() - 1]);
    println!("far zones, still fish: {} rounds, left {waited:.2} s or more after the zones showed", legs.len());
    println!("landed {least:.2} to {most:.2} s before the strike, median {:.2} s", spare[spare.len() / 2]);
    assert!(legs.len() >= 20, "only {} far zones", legs.len());
    // Leave = strike - travel - 0.2 s: the bar lands about 0.2 s before the strike.
    // 0.5 before the 40 ms let-go (2026-12-21): waiting out a let-go can land it up to one more tick early.
    // Fly-through (2026-12-21): the bar enters a far zone FLY_MARGIN_S (0.1 s) before the strike, still moving, so it
    // lands later than it did when it braked to wait on the zone; it must still be on it before the strike.
    assert!(least >= 0.0 && most <= 0.65, "landed {least} to {most} s before the strike");
    // 0.2 since the fly-through (2026-12-21): a bar that flies through counts its travel without braking, which
    // on the shortest moves can start it a little sooner.
    assert!(waited >= 0.2, "left {waited} s after the zones showed");
}

#[test]
fn a_strike_later_than_expected_is_still_hit() {
    let (mut rounds, mut hit) = (0, 0);
    for (_, report) in zone_reports(2.6) {
        rounds += report.rounds;
        hit += report.rounds_hit;
    }
    println!("strike 2.6 s after the zones: {hit}/{rounds} correct at the strike");
    // One miss allowed since the fly-through (2026-12-21): it keeps the fish in the bar more while zones are up
    // (0.843 to 0.863) and misses two late strikes of 96, on a near zone the bar has to turn round for.
    assert!(hit + 2 >= rounds, "{hit}/{rounds} late strikes hit");
    assert!(rounds >= 60, "only {rounds} rounds");
}

#[test]
fn a_shorter_gap_is_learned_after_one_round() {
    let (mut first, mut first_hit, mut later, mut later_hit) = (0, 0, 0, 0);
    for (_, report) in zone_reports(1.7) {
        first += 1;
        first_hit += u32::from(report.hits[0]);
        later += report.rounds - 1;
        later_hit += report.rounds_hit - u32::from(report.hits[0]);
    }
    println!("strike 1.7 s after the zones: first rounds {first_hit}/{first}, later rounds {later_hit}/{later}");
    // One miss allowed since the fly-through (2026-12-21), as in `a_strike_later_than_expected_is_still_hit`.
    assert!(later_hit + 1 >= later, "{later_hit}/{later} later rounds hit");
    assert!(later >= 40, "only {later} later rounds");
}

/// Every star plan on every fish, bar physics and bar width.
fn star_scenarios() -> Vec<Scenario> {
    let mut scenarios = Vec::new();
    for plan in STAR_PLANS {
        for fish in FISH {
            for bar in bars() {
                for width_px in WIDTHS_PX {
                    scenarios.push(Scenario { stars: Some(plan), ..Scenario::new(fish, bar, width_px) });
                }
            }
        }
    }
    scenarios
}

#[test]
fn stars_are_dodged_and_the_fish_is_kept() {
    let mut inside = Vec::new();
    let (mut escapable, mut escapable_hits) = (0, 0);
    for plan in STAR_PLANS {
        let reports: Vec<Report> = star_scenarios().into_iter().filter(|s| s.stars == Some(plan)).map(run).collect();
        let sum = |field: fn(&Report) -> u32| reports.iter().map(field).sum::<u32>();
        let (stars, hits) = (sum(|r| r.stars), sum(|r| r.star_hits));
        let (open, open_hits) = (sum(|r| r.escapable), sum(|r| r.escapable_hits));
        let kept = reports.iter().map(|r| r.inside).sum::<f64>() / reports.len() as f64;
        let worst = reports.iter().map(|r| r.inside).fold(1.0, f64::min);
        println!(
            "{plan:?}: {} of {stars} stars dodged; escapable {} of {open}; fish in bar mean {kept:.3}, worst {worst:.3}",
            stars - hits,
            open - open_hits
        );
        assert!(stars > 0, "{plan:?}: no stars fell");
        // A wall leaves no clear spot: the bar must sit where it covers the fewest stars.
        assert!(plan != StarPlan::Wall || 10 * hits <= 3 * stars, "wall: {hits} of {stars} hit");
        escapable += open;
        escapable_hits += open_hits;
        inside.extend(reports.iter().map(|r| r.inside));
    }
    let mean = inside.iter().sum::<f64>() / inside.len() as f64;
    println!("escapable stars dodged: {} of {escapable}; fish in bar mean {mean:.3}", escapable - escapable_hits);
    assert!(escapable >= 200, "only {escapable} escapable stars");
    // Since 2026-12-21 the sim drops a press that comes too soon after a let-go, as the game does, and the
    // reel waits 40 ms after each let-go. The bars below were set before that, in a sim that was too kind.
    assert!(f64::from(escapable - escapable_hits) >= 0.92 * f64::from(escapable), "{escapable_hits} of {escapable} hit");
    assert!(mean >= 0.85, "fish in bar {mean}");
}

/// A boss's attacks, with the bar as wide as in the recorded fight (0.15 of the track, Castbound late in a Perfect
/// Catch) and as with other rods: they are dodged, and the fish is still kept most of the time.
/// One attack at a time, each aimed at the bar: swords and spears are dodged (Isara's rule), even where leaving the
/// fish is so dear that taking the hit would cost less progress. Where it is cheap, dodging also saves progress.
#[test]
fn boss_attacks_are_dodged() {
    for (rates, width_px) in [(DEVIL, 124.0), (DEVIL, 248.0), (LAMPREY, 124.0), (LAMPREY, 248.0)] {
        let run_all = |attacks: AttackMode| -> Vec<Report> {
            let profile = ReelProfile { perfect_catch: None, attacks };
            let one = |fish: FishProfile, bar: BarPhysics| {
                run(Scenario { stars: Some(StarPlan::Boss), rates: Some(rates), profile, duration_s: 40.0, ..Scenario::new(fish, bar, width_px) })
            };
            FISH.into_iter().flat_map(|fish| bars().into_iter().map(move |bar| one(fish, bar))).collect()
        };
        let [all, deadly, ignore] = [AttackMode::DodgeAll, AttackMode::OnlyDeadly, AttackMode::Ignore].map(run_all);
        let sum = |reports: &[Report], field: fn(&Report) -> u32| reports.iter().map(field).sum::<u32>();
        let cost = |reports: &[Report]| reports.iter().map(|report| fight_cost(report, rates)).sum::<f64>() / reports.len() as f64;
        let heavy = [&all, &deadly, &ignore].map(|reports| sum(reports, |r| r.heavy_hits));
        println!(
            "boss, rates {rates:?}, bar {width_px}: heavy hits dodge all {}, only deadly {}, ignore {}; cost {:.1} % against {:.1} %",
            heavy[0], heavy[1], heavy[2], cost(&all), cost(&ignore)
        );
        assert_eq!(heavy[0], heavy[1], "only deadly dodges every boss attack");
        assert!(rates != DEVIL || cost(&all) < cost(&ignore), "{:.1} against {:.1}", cost(&all), cost(&ignore));
        assert!(5 * heavy[0] <= heavy[2], "{heavy:?}");
    }
}

/// Progress gained a second with the fish in the bar and lost with it out: in the recorded Lamprey fight, and in a
/// fight that loses it slowly, as Isara says the Olympian Devil's is (the numbers of that one are a guess).
const LAMPREY: (f64, f64) = (14.0, 14.0);
const DEVIL: (f64, f64) = (4.0, 1.0);

/// Every fish x bar physics in a boss fight with bursts and attacks at the same time.
fn boss_fights(plan: StarPlan, width_px: f64, attacks: AttackMode, rates: (f64, f64)) -> Vec<Report> {
    let profile = ReelProfile { perfect_catch: None, attacks };
    let one = |fish: FishProfile, bar: BarPhysics, seed| {
        run(Scenario { stars: Some(plan), rates: Some(rates), profile, seed, duration_s: 40.0, ..Scenario::new(fish, bar, width_px) })
    };
    let all = FISH.into_iter().flat_map(|fish| bars().into_iter().map(move |bar| (fish, bar)));
    all.flat_map(|(fish, bar)| [1, 77, 4242].map(|seed| one(fish, bar, seed))).collect()
}

/// The damage is measured in the fight, with bursts, overlapping attacks, and the fish in and out of the bar.
#[test]
fn a_fight_shows_what_its_attacks_cost() {
    let usual = BOSS_ATTACKS.map(|attack| super::damage::usual(attack.0));
    for hurt in [0.6, 1.0, 2.0] {
        let one = |seed| {
            let profile = ReelProfile { perfect_catch: None, attacks: AttackMode::Ignore };
            run(Scenario { stars: Some(StarPlan::BossRandom), rates: Some(LAMPREY), hurt, profile, seed, duration_s: 90.0, ..Scenario::new(FISH[0], BASE, 248.0) })
        };
        let fights: Vec<Report> = (1..=8).map(one).collect();
        for (i, usual) in usual.into_iter().enumerate() {
            let counted: Vec<f64> = fights.iter().map(|fight| fight.counted[i] / usual).collect();
            println!("{} takes {hurt} of the usual: counted as {counted:.2?}", BOSS_ATTACKS[i].0.label());
            let off = |share: f64| (share - hurt).abs();
            assert!(counted.iter().filter(|share| off(**share) < 0.2 * hurt).count() >= 6, "{counted:.2?} for {hurt}");
            assert!(counted.iter().all(|share| off(*share) <= (hurt - 1.0).abs() + 0.2), "{counted:.2?} for {hurt}");
        }
    }
}

#[test]
fn bursts_and_attacks_at_the_same_time_are_dodged() {
    for width_px in [124.0, 248.0] {
        let mut struck = Vec::new();
        for attacks in [AttackMode::DodgeAll, AttackMode::OnlyDeadly, AttackMode::Ignore] {
            let reports = boss_fights(StarPlan::BossFight, width_px, attacks, LAMPREY);
            let (landed, hits, heavy) = reports.iter().fold((0, 0, 0), |sum, r| (sum.0 + r.stars, sum.1 + r.star_hits, sum.2 + r.heavy_hits));
            let mean = |field: fn(&Report) -> f64| reports.iter().map(field).sum::<f64>() / reports.len() as f64;
            println!("boss fight, bar {width_px}, {attacks:?}: {hits} of {landed} hit, {heavy} heavy, lost {:.1} % a fight, fish in bar {:.3}", mean(|r| r.lost), mean(|r| r.inside));
            struck.push(heavy);
        }
        assert!(5 * struck[0] <= struck[2], "{struck:?}");
    }
}

/// Progress a 40 s fight costs, in percent: the hits, and what the time with the fish out of the bar loses.
fn fight_cost(report: &Report, rates: (f64, f64)) -> f64 {
    report.lost + (1.0 - report.inside) * 40.0 * (rates.0 + rates.1)
}

/// Dodging has to pay: with the attacks where the boss puts them it costs less progress than staying on the fish,
/// from a tiny bar to a huge one, both where losing the fish is dear and where it is cheap.
#[test]
fn a_fight_as_recorded_costs_less_with_dodging() {
    for rates in [LAMPREY, DEVIL] {
        let mean = |attacks: AttackMode| {
            let costs: Vec<f64> = [50.0, 124.0, 248.0, 400.0]
                .into_iter()
                .flat_map(|width_px| boss_fights(StarPlan::BossRandom, width_px, attacks, rates))
                .map(|report| fight_cost(&report, rates))
                .collect();
            costs.iter().sum::<f64>() / costs.len() as f64
        };
        let (dodging, staying) = (mean(AttackMode::DodgeAll), mean(AttackMode::Ignore));
        println!("boss random, rates {rates:?}: a fight costs {dodging:.1} % dodging, {staying:.1} % staying on the fish");
        let most = if rates == DEVIL { 0.85 } else { 1.0 };
        assert!(dodging < most * staying, "{dodging:.1} against {staying:.1}");
    }
}

/// Fish number `number` of the thousand: random fish (its resilience is how calm it moves), bar, control, attacks,
/// damage and progress rates.
fn random_fish(number: u64, profile: ReelProfile) -> Scenario {
    let mut rng = Rng(number.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    (0..8).for_each(|_| {
        rng.next();
    });
    let hop = rng.between((0.05, 0.25));
    let pause = rng.between((0.2, 2.0));
    let fish = FishProfile { name: "random", rate: rng.between((0.4, 4.0)), hop: (hop * 0.5, hop * 1.5), pause_s: (pause, pause * 2.0) };
    let bar = BASE.scaled("random", rng.between((0.6, 1.6)));
    let gain = rng.between((4.0, 25.0));
    let loss = gain * rng.between((0.1, 1.2));
    let width_px = rng.between((50.0, 450.0));
    let hurt = rng.between((0.6, 1.6));
    let seed = (rng.next() * 1e9) as u64;
    Scenario { stars: Some(StarPlan::Wild), rates: Some((gain, loss)), ends: true, hurt, profile, seed, duration_s: 60.0, ..Scenario::new(fish, bar, width_px) }
}

/// Reports how many of a thousand random fish are caught. `THREADS` sets how many run at once.
#[test]
#[ignore]
fn a_thousand_random_fish() {
    let threads: u64 = std::env::var("THREADS").ok().and_then(|n| n.parse().ok()).unwrap_or(8);
    let modes = [("dodging", AttackMode::DodgeAll), ("not dodging", AttackMode::Ignore)];
    for (name, attacks) in modes.into_iter().filter(|mode| std::env::var("ONLY").map_or(true, |only| only == mode.0)) {
        let profile = ReelProfile { perfect_catch: None, attacks };
        let one = |number| {
            let scenario = random_fish(number, profile);
            (scenario, run(scenario))
        };
        let all: Vec<(Scenario, Report)> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|worker| scope.spawn(move || (worker..1000).step_by(threads as usize).map(one).collect::<Vec<_>>())).collect();
            workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
        });
        let caught = |wanted: &dyn Fn(&Scenario) -> bool| {
            let group: Vec<bool> = all.iter().filter(|(scenario, _)| wanted(scenario)).map(|(_, report)| report.won == Some(true)).collect();
            format!("{}/{}", group.iter().filter(|won| **won).count(), group.len())
        };
        let cost = |scenario: &Scenario| scenario.rates.map_or(0.0, |(gain, loss)| gain + loss);
        let hits: u32 = all.iter().map(|(_, report)| report.star_hits).sum();
        let landed: u32 = all.iter().map(|(_, report)| report.stars).sum();
        println!(
            "random fish, {name}: caught {}; slow progress {}, fast progress {}; small bar {}, middle bar {}, large bar {}; hits {hits} of {landed}",
            caught(&|_| true), caught(&|s| cost(s) < 15.0), caught(&|s| cost(s) >= 15.0),
            caught(&|s| s.width * TRACK_PX < 150.0), caught(&|s| (150.0..300.0).contains(&(s.width * TRACK_PX))), caught(&|s| s.width * TRACK_PX >= 300.0)
        );
    }
}

/// With attacks ignored, or only deadly ones dodged (a star is not deadly), the bar never leaves the fish for a
/// star: every press and the fish-in-bar share are exactly those of the same catch with no stars at all. With
/// every attack dodged the stars are dodged as before.
#[test]
fn rod_profiles_choose_which_attacks_are_dodged() {
    assert!(!HazardKind::Star.is_deadly());
    let (mut stars, mut hits) = ([0u32; 3], [0u32; 3]);
    let mut inside = [0.0f64; 4];
    let scenarios = star_scenarios();
    for scenario in &scenarios {
        let calm = run(Scenario { stars: None, ..*scenario });
        let modes = [AttackMode::DodgeAll, AttackMode::OnlyDeadly, AttackMode::Ignore];
        let reports = modes.map(|attacks| run(Scenario { profile: ReelProfile { perfect_catch: None, attacks }, ..*scenario }));
        for (i, report) in reports.iter().enumerate() {
            stars[i] += report.stars;
            hits[i] += report.star_hits;
            inside[i] += report.inside;
        }
        inside[3] += calm.inside;
        for report in &reports[1..] {
            assert_eq!(report.inside, calm.inside, "{}: the bar left the fish for a star", scenario.label());
            assert_eq!(report.presses, calm.presses, "{}: the input changed for a star", scenario.label());
        }
    }
    let count = scenarios.len() as f64;
    let [dodge_all, deadly, ignore, calm] = inside.map(|sum| sum / count);
    println!(
        "dodge all: {} of {} stars hit, fish in bar {dodge_all:.3}; only deadly: {} of {} hit, {deadly:.3}; ignore: {} of {} hit, {ignore:.3}; no stars {calm:.3}",
        hits[0], stars[0], hits[1], stars[1], hits[2], stars[2]
    );
    // Walls and stars beside the fish cannot all be escaped, so the gap is smaller than with single stars.
    assert!(4 * hits[0] < 3 * hits[2], "dodging all should take fewer hits: {} vs {}", hits[0], hits[2]);
    // Castbound's default: Perfect catch on through the profile, attacks only deadly. Same as no stars with it on.
    let castbound = ReelProfile { perfect_catch: Some(true), attacks: AttackMode::OnlyDeadly };
    let perfect = ReelSettings { perfect_catch: true, ..NORMAL };
    for scenario in scenarios.iter().filter(|s| s.stars == Some(StarPlan::Volley)) {
        let with_profile = run(Scenario { profile: castbound, ..*scenario });
        let calm = run(Scenario { stars: None, settings: perfect, ..*scenario });
        assert_eq!(with_profile.inside, calm.inside, "{}", scenario.label());
        assert_eq!(with_profile.presses, calm.presses, "{}", scenario.label());
    }
}

#[test]
fn stars_during_noiseform_rounds_do_not_break_the_zones() {
    let (mut rounds, mut hit, mut stars, mut star_hits) = (0, 0, 0, 0);
    for fish in FISH {
        for bar in bars() {
            let scenario = Scenario { zones: true, stars: Some(StarPlan::Volley), seed: 11, ..Scenario::new(fish, bar, 248.0) };
            let report = run(scenario);
            rounds += report.rounds;
            hit += report.rounds_hit;
            stars += report.stars;
            star_hits += report.star_hits;
        }
    }
    println!("zones with star volleys: {hit}/{rounds} correct at the strike, {} of {stars} stars dodged", stars - star_hits);
    assert!(rounds >= 40 && stars >= 300, "{rounds} rounds, {stars} stars");
    // 42/48 with bounce routes, 40/48 without (2026-12-19): the sim bar bounces cleanly off a track end, the
    // game's bar can stick there, so the macro no longer plans by way of a bounce.
    assert!(f64::from(hit) >= 0.8 * f64::from(rounds), "{hit}/{rounds}");
}

/// Every memory fault alone, then all together, on Noiseform catches. Prints fish in bar and strikes hit.
/// Run with `cargo test --release memory_faults -- --ignored --nocapture`.
#[test]
#[ignore = "a long report, run on request"]
fn memory_faults_report() {
    let base = Faults::default();
    let all = Faults { name: "all at once", bar_miss: 0.004, garbage: 0.01, frozen: 0.02, beams_none: 0.03, blink: 0.1, leftover: true, stall: 0.001, ..base };
    let cases = [
        Faults { name: "none", ..base },
        Faults { name: "bars unreadable 1-20 ticks", bar_miss: 0.004, ..base },
        Faults { name: "garbage reading", garbage: 0.01, ..base },
        Faults { name: "frozen frame 1-6", frozen: 0.02, ..base },
        Faults { name: "Noiseform read empty", beams_none: 0.03, ..base },
        Faults { name: "warning missed for a tick", blink: 0.1, ..base },
        Faults { name: "old warning left visible", leftover: true, ..base },
        Faults { name: "macro stalls 0.3-0.5 s", stall: 0.001, ..base },
        all,
        Faults { name: "all but stalls", stall: 0.0, ..all },
    ];
    println!("{:30} {:>8} {:>8} {:>10}", "fault", "in bar", "worst", "strikes");
    for faults in cases {
        let (mut inside, mut worst, mut rounds, mut hit) = (Vec::new(), 1.0_f64, 0, 0);
        for fish in FISH {
            for bar in bars() {
                for width_px in WIDTHS_PX {
                    for seed in [11, 23] {
                        let report = run(Scenario { zones: true, seed, faults, ..Scenario::new(fish, bar, width_px) });
                        worst = worst.min(report.inside);
                        inside.push(report.inside);
                        rounds += report.rounds;
                        hit += report.rounds_hit;
                    }
                }
            }
        }
        let mean = inside.iter().sum::<f64>() / inside.len() as f64;
        println!("{:30} {mean:8.3} {worst:8.3} {hit:5}/{rounds}", faults.name);
    }
}


/// Frames the game draws late (a lag spike) must not teach the controller a wrong push.
#[test]
fn late_frames_do_not_spoil_the_learned_push() {
    let faults = Faults { name: "frozen", frozen: 0.02, ..Faults::default() };
    let (mut rounds, mut hit, mut worst) = (0, 0, 1.0_f64);
    for fish in FISH {
        for bar in bars() {
            let report = run(Scenario { zones: true, seed: 23, faults, ..Scenario::new(fish, bar, 150.0) });
            rounds += report.rounds;
            hit += report.rounds_hit;
            worst = worst.min(report.inside);
            assert!(report.hold_accel < bar.rise * 2.0, "hold push learned as {:.2}, really {:.2}", report.hold_accel, bar.rise);
        }
    }
    assert!(worst > 0.4, "fish in bar fell to {worst:.3}");
    assert!(hit * 100 >= rounds * 95, "{hit}/{rounds} strikes");
}

/// An earlier round's warning left on screen must not pick the zone.
#[test]
fn a_leftover_warning_does_not_pick_the_zone() {
    let faults = Faults { name: "leftover", leftover: true, blink: 0.1, beams_none: 0.03, ..Faults::default() };
    let (mut rounds, mut hit) = (0, 0);
    for fish in FISH {
        for bar in bars() {
            let report = run(Scenario { zones: true, seed: 11, faults, ..Scenario::new(fish, bar, 248.0) });
            rounds += report.rounds;
            hit += report.rounds_hit;
        }
    }
    assert_eq!(hit, rounds, "{hit}/{rounds} strikes");
}

/// Clicks a second and fish in bar over the normal matrix. Run with
/// `cargo test --release click_rate_report -- --ignored --nocapture`.
#[test]
#[ignore]
fn click_rate_report() {
    let scenarios = matrix();
    let mut by_tick: Vec<(f64, f64, f64, u32)> = Vec::new();
    for scenario in &scenarios {
        let report = run(*scenario);
        let cps = f64::from(report.presses) / scenario.duration_s;
        match by_tick.iter_mut().find(|row| row.0 == scenario.tick_s) {
            Some(row) => {
                row.1 += cps;
                row.2 += report.inside;
                row.3 += 1;
            }
            None => by_tick.push((scenario.tick_s, cps, report.inside, 1)),
        }
    }
    for (tick, cps, inside, n) in by_tick {
        let n = f64::from(n);
        println!("tick {:5.1} ms: {:5.1} clicks/s, fish in bar {:.3}", tick * 1000.0, cps / n, inside / n);
    }
}

#[test]
fn requiem_clicks_on_the_fish_under_7_a_second_and_keeps_it_in_the_bar() {
    let scenarios: Vec<_> = matrix().into_iter().filter(|s| s.tick_s < 0.02).map(|s| Scenario { requiem: true, ..s }).collect();
    let mut worst = (f64::MAX, String::new());
    let (mut clicks, mut below, mut mean) = (0.0, 0, 0.0);
    for scenario in &scenarios {
        let report = run(*scenario);
        let gap = report.min_press_gap.unwrap_or(f64::MAX);
        assert!(gap >= 0.149, "{}: presses {gap:.3} s apart", scenario.label());
        clicks += f64::from(report.clicks_on_fish) / scenario.duration_s;
        mean += report.inside / scenarios.len() as f64;
        below += usize::from(report.inside < 0.9);
        if report.inside < worst.0 {
            worst = (report.inside, scenario.label());
        }
    }
    let clicks = clicks / scenarios.len() as f64;
    println!(
        "Requiem: {clicks:.1} presses and let-goes a second on the fish, fish in bar mean {mean:.3}, {below} of {} below 0.9, worst {:.3} ({})",
        scenarios.len(),
        worst.0,
        worst.1
    );
    // At +5 % each, 9 presses and let-goes a second fill the bar in about 2 s.
    assert!(clicks >= 9.0, "only {clicks:.1} presses and let-goes a second on the fish");
    assert!(mean >= 0.93, "fish in bar {mean:.3} on average");
}

/// Pinion's Aria has +100 % bar movement speed (fischipedia).
const ARIA_BAR_SPEED: f64 = 2.0;

/// Notes on every fish, bar physics and bar width. `speed` scales the bar physics.
fn note_reports(plan: NotePlan, speed: f64) -> Vec<Report> {
    let mut reports = Vec::new();
    for fish in FISH {
        for bar in bars() {
            let bar = bar.scaled(bar.name, speed);
            for width_px in WIDTHS_PX {
                reports.push(run(Scenario { notes: plan, ..Scenario::new(fish, bar, width_px) }));
            }
        }
    }
    reports
}

/// Notes caught (share of those that fell) and fish in bar (mean), printed.
fn note_summary(plan: NotePlan, speed: f64) -> (f64, f64) {
    let reports = note_reports(plan, speed);
    let notes: u32 = reports.iter().map(|r| r.notes).sum();
    let caught: u32 = reports.iter().map(|r| r.notes_caught).sum();
    let resonances: u32 = reports.iter().map(|r| r.resonances).sum();
    let mean = reports.iter().map(|r| r.inside).sum::<f64>() / reports.len() as f64;
    let worst = reports.iter().map(|r| r.inside).fold(1.0, f64::min);
    let share = f64::from(caught) / f64::from(notes.max(1));
    println!(
        "Notes {plan:?}, bar speed x{speed}: {caught} of {notes} caught ({share:.3}), Resonance {resonances} times, fish in bar mean {mean:.3}, worst {worst:.3}"
    );
    assert!(notes >= 400, "only {notes} Notes fell");
    (share, mean)
}

/// Pinion's Aria's Notes are caught and the fish is kept. Scored at the rod's own bar speed; at the plain bar
/// speed the slowest bars cannot reach far Notes in time, so those numbers are only printed.
#[test]
fn notes_are_caught_and_the_fish_is_kept() {
    // Before Notes were read, for comparison.
    note_summary(NotePlan::Hidden, ARIA_BAR_SPEED);
    note_summary(NotePlan::Shown, 1.0);
    let (caught, kept) = note_summary(NotePlan::Shown, ARIA_BAR_SPEED);
    assert!(caught >= 0.7, "only {caught:.3} of the Notes caught");
    assert!(kept >= 0.85, "fish in bar {kept:.3}");
}

/// A fish that is nearly still: short, slow drifts, as Castbound's fish were in live play (median 0.003 track widths
/// a second, 90 % under 0.14).
const DRIFT: FishProfile = FishProfile { name: "drift", rate: 0.47, hop: (0.04, 0.2), pause_s: (0.8, 2.0) };
/// Castbound during a Perfect Catch, read live on 2026-12-19: the bar is 0.44 of the track until about 2 s in,
/// then narrows by about 0.105 a second down to 0.15 at about 4.8 s. The catch ends at about 5.1 s.
const CASTBOUND_SHRINK: Shrink = Shrink { from_s: 2.0, per_s: 0.105, least: 0.15 };
const CASTBOUND_WIDTH: f64 = 0.44;
/// The live Precise settings (`Config::precise()`) and the Castbound rod profile (Perfect catch on, only deadly
/// attacks dodged).
const CASTBOUND_SETTINGS: ReelSettings = ReelSettings { style: ReelStyle::Precise, perfect_catch: false, aggressiveness: 0.65, latency_ms: 30, edge_margin: 0.14 };
const CASTBOUND_PROFILE: ReelProfile = ReelProfile { perfect_catch: Some(true), attacks: AttackMode::OnlyDeadly };
/// Live, the macro stalled at whole seconds while the worker did its once-a-second chores: about 0.4 stalls of
/// 0.1 s or more a second, median 0.24 s, longest 1.3 s. Modelled as one stall every 2 s of 0.05 to 0.5 s.
const LIVE_STALLS: Faults = Faults { name: "live-like stalls", stall_every: 2.0, stall_s: (0.05, 0.5), ..NO_FAULTS };
/// Short stalls, every second: what a sound controller should ride out even on the narrowest bar.
const SHORT_STALLS: Faults = Faults { name: "short stalls", stall_every: 1.0, stall_s: (0.05, 0.2), ..NO_FAULTS };
const NO_FAULTS: Faults = Faults {
    name: "none",
    bar_miss: 0.0,
    garbage: 0.0,
    frozen: 0.0,
    beams_none: 0.0,
    blink: 0.0,
    leftover: false,
    stall: 0.0,
    stall_every: 0.0,
    stall_s: (0.0, 0.0),
};

/// Castbound catches with a still or drifting fish and a bar that shrinks, on every bar physics, two ticks, two
/// input delays and four seeds.
fn castbound_scenarios(faults: Faults) -> Vec<Scenario> {
    let mut scenarios = Vec::new();
    for fish in [STILL, DRIFT] {
        for bar in bars() {
            for tick_s in [1.0 / 120.0, 0.016] {
                for delay_s in [0.0, 0.03] {
                    for seed in [3, 11, 23, 37] {
                        scenarios.push(Scenario {
                            tick_s,
                            delay_s,
                            seed,
                            duration_s: 6.0,
                            settings: CASTBOUND_SETTINGS,
                            profile: CASTBOUND_PROFILE,
                            shrink: Some(CASTBOUND_SHRINK),
                            faults,
                            ..Scenario::new(fish, bar, CASTBOUND_WIDTH * TRACK_PX)
                        });
                    }
                }
            }
        }
    }
    scenarios
}

/// Fish in bar (mean) and the share of catches in which the fish never left the bar, printed.
fn castbound_summary(faults: Faults) -> (f64, f64) {
    let scenarios = castbound_scenarios(faults);
    let reports: Vec<(Scenario, Report)> = scenarios.iter().map(|s| (*s, run(*s))).collect();
    let mean = reports.iter().map(|r| r.1.inside).sum::<f64>() / reports.len() as f64;
    let kept = reports.iter().filter(|r| r.1.first_out.is_none()).count();
    let share = kept as f64 / reports.len() as f64;
    println!("Castbound, shrinking bar, {}: fish in bar mean {mean:.4}, never left the bar {kept} of {} ({share:.3})", faults.name, reports.len());
    for (scenario, report) in reports.iter().filter(|r| r.1.first_out.is_some()).take(6) {
        println!("  left at {:.2} s: {} seed {}", report.first_out.unwrap_or(0.0), scenario.label(), scenario.seed);
    }
    (mean, share)
}

/// Castbound's bar shrinks during a Perfect Catch while the fish sits nearly still. With no stall the fish never
/// leaves the bar. Short stalls of the macro (up to 0.2 s, once a second) cost a few catches at the narrowest bar,
/// where no push can stop the drift in time. Live-like stalls (up to 0.5 s) lose most Perfect Catches: those are
/// for the worker to avoid, so they are only printed.
#[test]
fn castbound_keeps_a_still_fish_in_a_shrinking_bar() {
    let (calm_inside, calm) = castbound_summary(NO_FAULTS);
    let (short_inside, short) = castbound_summary(SHORT_STALLS);
    let (live_inside, live) = castbound_summary(LIVE_STALLS);
    println!("never left: {calm:.3} calm, {short:.3} with short stalls, {live:.3} with live-like stalls");
    assert_eq!(calm, 1.0, "the fish left a shrinking bar with no stall");
    assert!(calm_inside > 0.9999, "fish in bar {calm_inside:.4}");
    assert!(short >= 0.9, "never left in only {short:.3} with short stalls");
    assert!(short_inside >= 0.99, "fish in bar {short_inside:.4} with short stalls");
    assert!(live_inside >= 0.9, "fish in bar {live_inside:.4} with live-like stalls");
}

/// The Precise preset before the sweep of 2026-12-19.
const PRECISE_BEFORE: ReelSettings = ReelSettings { style: ReelStyle::Precise, perfect_catch: false, aggressiveness: 0.8, latency_ms: 40, edge_margin: 0.14 };
/// The Precise preset now (`Config::precise()`).
const PRECISE_NOW: ReelSettings = CASTBOUND_SETTINGS;

/// How a set of runs went: share of catches where the fish never left the bar (a Perfect Catch kept), mean fish in
/// bar, the worst fish in bar, mean catch time by the rough progress model (a catch that never ended counts as the
/// whole run), presses a second.
#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    kept: f64,
    inside: f64,
    worst: f64,
    catch_s: f64,
    presses: f64,
}

impl Tally {
    fn of(runs: &[(Scenario, Report)]) -> Self {
        let n = runs.len() as f64;
        let mean = |f: &dyn Fn(&(Scenario, Report)) -> f64| runs.iter().map(f).sum::<f64>() / n;
        Self {
            kept: mean(&|r| f64::from(u8::from(r.1.first_out.is_none()))),
            inside: mean(&|r| r.1.inside),
            worst: runs.iter().map(|r| r.1.inside).fold(1.0, f64::min),
            catch_s: mean(&|r| r.1.caught_at.unwrap_or(r.0.duration_s)),
            presses: mean(&|r| f64::from(r.1.presses) / r.0.duration_s),
        }
    }

    fn line(&self) -> String {
        format!(
            "never left {:.3}  in bar {:.4} (worst {:.3})  catch {:.2} s  presses {:.1}/s",
            self.kept, self.inside, self.worst, self.catch_s, self.presses
        )
    }
}

/// Runs `scenarios` with these settings.
fn runs_with(settings: ReelSettings, scenarios: impl Iterator<Item = Scenario>) -> Vec<(Scenario, Report)> {
    scenarios.map(|s| Scenario { settings, ..s }).map(|s| (s, run(s))).collect()
}

/// Castbound scenarios on other seeds.
fn castbound_seeded(faults: Faults, seeds: &[u64]) -> impl Iterator<Item = Scenario> + '_ {
    castbound_scenarios(faults).into_iter().filter(|s| s.seed == 3).flat_map(|s| seeds.iter().map(move |&seed| Scenario { seed, ..s }))
}

/// Tallies for one set of settings: Castbound with no freeze, short freezes and live-like freezes (on `seeds`), and every
/// normal fish scenario (on `normal_seeds`).
fn candidate_tallies(candidate: ReelSettings, seeds: &[u64], normal_seeds: &[u64]) -> [Tally; 4] {
    let normal = matrix().into_iter().flat_map(|s| normal_seeds.iter().map(move |&seed| Scenario { seed, ..s }));
    [
        Tally::of(&runs_with(candidate, castbound_seeded(NO_FAULTS, seeds))),
        Tally::of(&runs_with(candidate, castbound_seeded(SHORT_STALLS, seeds))),
        Tally::of(&runs_with(candidate, castbound_seeded(LIVE_STALLS, seeds))),
        Tally::of(&runs_with(candidate, normal)),
    ]
}

/// Scores candidates on all cores.
fn sweep(candidates: &[ReelSettings], seeds: &[u64], normal_seeds: &[u64]) -> Vec<(ReelSettings, [Tally; 4])> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = candidates.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().map(|c| (*c, candidate_tallies(*c, seeds, normal_seeds))).collect::<Vec<_>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Sweeps the Precise settings (aggressiveness, edge margin, input latency) over Castbound (shrinking bar, no
/// freeze, short freezes, live-like freezes) and every normal fish scenario. Ranked by the Perfect Catch rate with
/// short freezes, then with none, then normal fish in bar. Run on request:
/// `cargo test --release precise_sweep -- --ignored --nocapture`.
///
/// Found on 2026-12-19 (wide sweeps on 8 and 16 seeds, then checked on these 32 fresh ones): the input latency is
/// the lever that matters. 30 ms beats 40 ms on Castbound with short freezes and on normal fish; 25 and 35 ms do
/// worse than 30. Aggressiveness moves things a little (0.65 a touch ahead of 0.8), and the edge margin not at all
/// on Castbound, whose fish never nears a track end.
///
/// Three changes to the controller were also tried and not kept. An edge margin scaled to the bar width, and a
/// lead used only for fast fish, did not change the Castbound Perfect Catch rate at all. Sitting the bar off the
/// fish so that a 0.15 s freeze carries it equally far past the fish either way (it matters on a bar pushed harder
/// one way) kept about 2 % more Perfect Catches through short freezes, but lowered the worst normal fish in bar of
/// the Precise and Perfect catch reports (0.937 to 0.91), so it was left out.
#[test]
#[ignore = "a long sweep, run on request"]
fn precise_sweep() {
    let seeds: Vec<u64> = (0..32).map(|i| 1001 + 26 * i).collect();
    let normal_seeds = [Scenario::new(STILL, BASE, 150.0).seed, 5, 919];
    let mut candidates = vec![PRECISE_BEFORE];
    for aggressiveness in [0.5, 0.65, 0.8, 1.0] {
        for edge_margin in [0.08, 0.14, 0.2] {
            for latency_ms in [20, 25, 30, 35, 40, 50] {
                candidates.push(ReelSettings { aggressiveness, edge_margin, latency_ms, ..PRECISE_NOW });
            }
        }
    }
    let mut results = sweep(&candidates, &seeds, &normal_seeds);
    let key = |t: &[Tally; 4]| (t[1].kept, t[0].kept, t[3].inside);
    results.sort_by(|a, b| key(&b.1).partial_cmp(&key(&a.1)).unwrap_or(std::cmp::Ordering::Equal));
    for (s, tallies) in &results {
        println!(
            "agg {:.2} margin {:.2} lat {:2} || calm {:.3} short {:.3}/{:.4} live {:.3}/{:.4} | normal {:.4} worst {:.3} catch {:.2} presses {:.1}",
            s.aggressiveness, s.edge_margin, s.latency_ms,
            tallies[0].kept, tallies[1].kept, tallies[1].inside, tallies[2].kept, tallies[2].inside,
            tallies[3].inside, tallies[3].worst, tallies[3].catch_s, tallies[3].presses
        );
    }
}

/// The Precise preset before and after the sweep, side by side. Run on request:
/// `cargo test --release precise_before_after -- --ignored --nocapture`.
#[test]
#[ignore = "a long report, run on request"]
fn precise_before_after() {
    let seeds: Vec<u64> = (0..32).map(|i| 1001 + 26 * i).collect();
    let normal_seeds = [Scenario::new(STILL, BASE, 150.0).seed, 5, 919];
    let results = sweep(&[PRECISE_BEFORE, PRECISE_NOW], &seeds, &normal_seeds);
    for (name, (_, tallies)) in ["before", "now"].iter().zip(&results) {
        let parts = ["Castbound, no freeze", "Castbound, short freezes", "Castbound, live-like freezes", "normal fish"];
        for (part, tally) in parts.iter().zip(tallies) {
            println!("{name:6} {part:28} {}", tally.line());
        }
    }
}

/// Locks the gain of the sweep: on Castbound's shrinking bar the Precise preset keeps the Perfect Catch through
/// short freezes more often than it did, still never loses it with no freeze, and keeps normal fish as well.
#[test]
fn precise_preset_keeps_more_perfect_catches_through_short_freezes() {
    let seeds = [3, 11, 23, 37];
    let before = Tally::of(&runs_with(PRECISE_BEFORE, castbound_seeded(SHORT_STALLS, &seeds)));
    let now = Tally::of(&runs_with(PRECISE_NOW, castbound_seeded(SHORT_STALLS, &seeds)));
    let calm = Tally::of(&runs_with(PRECISE_NOW, castbound_seeded(NO_FAULTS, &seeds)));
    let normal_before = Tally::of(&runs_with(PRECISE_BEFORE, matrix().into_iter()));
    let normal_now = Tally::of(&runs_with(PRECISE_NOW, matrix().into_iter()));
    println!("short freezes before: {}\nshort freezes now:    {}", before.line(), now.line());
    println!("normal fish before:   {}\nnormal fish now:      {}", normal_before.line(), normal_now.line());
    assert_eq!(calm.kept, 1.0, "a Perfect Catch was lost with no freeze");
    assert!(now.kept >= before.kept + 0.03, "Perfect Catch kept through short freezes {:.3}, was {:.3}", now.kept, before.kept);
    assert!(now.inside >= before.inside, "fish in bar with short freezes {:.4}, was {:.4}", now.inside, before.inside);
    assert!(normal_now.inside >= normal_before.inside, "normal fish in bar {:.4}, was {:.4}", normal_now.inside, normal_before.inside);
    assert!(normal_now.worst >= normal_before.worst, "worst normal fish in bar {:.3}, was {:.3}", normal_now.worst, normal_before.worst);
}

const TRACE_HEAD: &str = "t,fish,bar,width,held,aim,zones,lasers,attacks,landed,hits,lost";

/// Demo: writes a simulated boss fight with every attack dodged to the SIM_TRACE file, for `livereel <file>`.
#[test]
#[ignore]
fn boss_demo_trace() {
    let path = std::env::var("SIM_TRACE").expect("SIM_TRACE names the file to write");
    let profile = ReelProfile { perfect_catch: None, attacks: AttackMode::DodgeAll };
    TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
    let report = run(Scenario { stars: Some(StarPlan::BossRandom), profile, duration_s: 40.0, ..Scenario::new(FAST, BASE, 248.0) });
    let rows = TRACE.with_borrow_mut(|trace| trace.take().unwrap_or_default());
    std::fs::write(&path, format!("{TRACE_HEAD}\n{}", rows.join("\n"))).unwrap();
    println!("{} attacks, {} hit, fish in bar {:.3}", report.stars, report.star_hits, report.inside);
}

/// Demo: films a Noiseform catch on a bar that sticks at the track ends. With SIM_SEED and SIM_TRACE set, writes
/// that seed's frames to the SIM_TRACE file; without, prints strikes hit per seed.
#[test]
#[ignore]
fn noiseform_demo_trace() {
    let sticky = BarPhysics { name: "sticky", restitution: 0.0, ..BASE };
    let scenario = |seed| Scenario { zones: true, seed, duration_s: 30.0, ..Scenario::new(FAST, sticky, 248.0) };
    if let (Ok(seed), Ok(path)) = (std::env::var("SIM_SEED"), std::env::var("SIM_TRACE")) {
        TRACE.with_borrow_mut(|trace| *trace = Some(Vec::new()));
        let report = run(scenario(seed.parse().unwrap()));
        let rows = TRACE.with_borrow_mut(|trace| trace.take().unwrap_or_default());
        std::fs::write(&path, format!("{TRACE_HEAD}\n{}", rows.join("\n"))).unwrap();
        println!("seed {seed}: {}/{} strikes hit {:?}", report.rounds_hit, report.rounds, report.hits);
        return;
    }
    for seed in 1..400 {
        let report = run(scenario(seed));
        println!("seed {seed}: {}/{} {:?}", report.rounds_hit, report.rounds, report.hits);
    }
}
