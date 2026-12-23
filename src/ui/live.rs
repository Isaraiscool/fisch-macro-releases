// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Live reel window (dev-tools): draws what the macro reads in the reel as it happens: the fish, the bar, the
//! progress and every attack with the time left. It only reads. Nothing is pressed and nothing is recorded.
//! It can also play a simulated fight from a file (`livereel <file>`, written by the test `boss_demo_trace`).

use super::theme;
use crate::cli;
use crate::fishing::{FishingGame, ReelBars, ReelState};
use crate::game::MemoryGame;
use crate::reel::{Hazard, HazardKind};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, vec2};
use std::time::{Duration, Instant};

pub const TITLE: &str = "Lurebound live reel";
pub const DEMO_TITLE: &str = "Lurebound demo";
pub const SIZE: [f32; 2] = [860.0, 330.0];
const ATTACH_EVERY: Duration = Duration::from_secs(3);
/// With nothing but faults for this long the game is looked for again.
const FAULTY_FOR: Duration = Duration::from_secs(3);
/// Time between two looks at the game, with the reel up and without.
const REELING: Duration = Duration::from_millis(16);
const IDLE: Duration = Duration::from_millis(150);
const MARGIN: f32 = 24.0;
const TRACK_HEIGHT: f32 = 34.0;
/// The track is this far below the header, so attacks have room to come in.
const SKY: f32 = 170.0;
/// Seconds an arrow flies, the second its arc is highest, and the seconds a spear is seen falling.
const ARROW_S: f32 = 0.78;
const ARROW_PEAK_S: f32 = 0.2;
const SPEAR_FALL_S: f32 = 1.0;
/// Seconds a sword's swing takes, at its end.
const SWING_S: f32 = 0.16;
const WEAPON: f32 = 46.0;

#[derive(Default)]
pub struct LiveApp {
    memory: Option<MemoryGame>,
    last_try: Option<Instant>,
    last_good: Option<Instant>,
    problem: String,
    demo: Option<Demo>,
}

/// One frame of a demo: its second, the reel, the attacks that landed so far and how many of them hit.
struct Frame {
    at: f32,
    bars: ReelBars,
    landed: u32,
    hits: u32,
    /// Progress the hits cost so far, in percent.
    lost: f32,
}

/// A simulated fight, played at normal speed over and over.
struct Demo {
    frames: Vec<Frame>,
    start: Instant,
}

impl Frame {
    fn parse(line: &str) -> Option<Self> {
        let cells: Vec<&str> = line.split(',').collect();
        let number = |at: usize| cells.get(at)?.parse::<f32>().ok();
        let count = |at: usize| cells.get(at)?.parse::<u32>().ok();
        let hazards = cells.get(8)?.split('|').filter(|cell| !cell.is_empty()).map(attack).collect::<Option<_>>()?;
        let (fish, bar_center, bar_width) = (number(1)?, number(2)?, number(3)?);
        let bars = ReelBars { fish, bar_center, bar_width, known_destination: None, beams: None, hazards, notes: Vec::new(), resonance: false };
        Some(Self { at: number(0)?, bars, landed: count(9)?, hits: count(10)?, lost: number(11)? })
    }
}

/// An attack written as `x:width:seconds left:kind`.
fn attack(cell: &str) -> Option<Hazard> {
    let parts: Vec<&str> = cell.split(':').collect();
    let [x, width, eta, kind] = parts[..] else { return None };
    let kind = [HazardKind::Star, HazardKind::Sword, HazardKind::Arrow, HazardKind::Spear].into_iter().find(|known| format!("{known:?}") == kind)?;
    Some(Hazard { x: x.parse().ok()?, width: width.parse().ok()?, eta: eta.parse().ok(), kind })
}

impl Demo {
    fn parse(text: &str) -> Result<Self, String> {
        let frames: Vec<Frame> = text.lines().skip(1).map(Frame::parse).collect::<Option<_>>().ok_or("The demo file has a broken line.")?;
        if frames.is_empty() {
            return Err("The demo file is empty.".into());
        }
        Ok(Self { frames, start: Instant::now() })
    }

    /// The frame shown `seconds` after the start.
    fn frame(&self, seconds: f32) -> &Frame {
        let length = self.frames[self.frames.len() - 1].at.max(0.1);
        let at = seconds % length;
        let next = self.frames.partition_point(|frame| frame.at <= at);
        &self.frames[next.saturating_sub(1)]
    }

    fn show(&self, ui: &Ui) {
        let frame = self.frame(self.start.elapsed().as_secs_f32());
        let head = format!("DEMO, simulated     Dodged {} of {}     Progress lost {:.0}%     Fish {}", frame.landed.saturating_sub(frame.hits), frame.landed, frame.lost, fish_place(&frame.bars));
        draw(ui, &frame.bars, &head);
        ui.ctx().request_repaint_after(REELING);
    }
}

fn colour(kind: HazardKind) -> Color32 {
    match kind {
        HazardKind::Star => Color32::from_rgb(240, 200, 70),
        HazardKind::Sword => Color32::from_rgb(235, 80, 80),
        HazardKind::Arrow => Color32::from_rgb(90, 170, 255),
        HazardKind::Spear => Color32::from_rgb(255, 150, 50),
    }
}

/// The attack's name, seconds left and whether the bar is on its spot right now.
fn attack_line(hazard: &Hazard, bars: &ReelBars) -> String {
    let (left, right) = (bars.bar_center - bars.bar_width / 2.0, bars.bar_center + bars.bar_width / 2.0);
    let on_bar = left < hazard.x + hazard.width && right > hazard.x;
    let time = hazard.eta.map_or("now".to_string(), |eta| format!("{eta:.1} s"));
    format!("{} {time}{}", hazard.kind.label(), if on_bar { ", ON THE BAR" } else { "" })
}

fn fish_place(bars: &ReelBars) -> &'static str {
    if (bars.fish - bars.bar_center).abs() <= bars.bar_width / 2.0 { "in the bar" } else { "outside the bar" }
}

fn reel_head(bars: &ReelBars, progress: Option<f32>) -> String {
    let shown = progress.map_or("?".to_string(), |percent| format!("{percent:.0}%"));
    format!("Progress {shown}     Fish {}", fish_place(bars))
}

impl LiveApp {
    pub fn demo(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self { demo: Some(Demo::parse(&text)?), ..Self::default() })
    }

    fn attach(&mut self, now: Instant) {
        if self.memory.is_some() || self.last_try.is_some_and(|at| now - at < ATTACH_EVERY) {
            return;
        }
        // The offsets site is asked once; later tries use what is on this PC.
        let first = self.last_try.is_none();
        self.last_try = Some(now);
        match cli::attach_sparing(|_| first).game {
            Ok(game) => (self.memory, self.last_good) = (Some(MemoryGame::new(game)), Some(now)),
            Err(reason) => self.problem = reason,
        }
    }

    fn read(&mut self, now: Instant) -> Option<ReelState> {
        let read = self.memory.as_mut()?.reel();
        match read {
            Ok(state) => {
                self.last_good = Some(now);
                Some(state)
            }
            Err(fault) => {
                self.problem = fault.to_string();
                if self.last_good.is_none_or(|at| now - at > FAULTY_FOR) {
                    self.memory = None;
                }
                None
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::black());
        if let Some(demo) = &self.demo {
            return demo.show(ui);
        }
        let now = Instant::now();
        self.attach(now);
        let state = self.read(now);
        match (&state, self.memory.is_some()) {
            (Some(ReelState { gui_visible: true, bars: Some(bars), progress_percent }), _) => draw(ui, bars, &reel_head(bars, *progress_percent)),
            (Some(_), _) => message(ui, "Watching. Hook a fish and the reel shows here."),
            (None, true) => message(ui, &format!("Can't read the reel: {}", self.problem)),
            (None, false) => message(ui, &format!("Waiting for Roblox: {}", self.problem)),
        }
        let reeling = state.is_some_and(|state| state.gui_visible);
        ui.ctx().request_repaint_after(if reeling { REELING } else { IDLE });
    }
}

fn message(ui: &Ui, text: &str) {
    let middle = ui.max_rect().center();
    ui.painter().text(middle, Align2::CENTER_CENTER, text, FontId::proportional(theme::TITLE), theme::dim());
}

/// How far above its landing an arrow is, `flown` seconds after its launch, as a share of the highest point.
fn arc(flown: f32) -> f32 {
    let fall = |t: f32| (t - ARROW_PEAK_S).powi(2);
    1.0 - fall(flown) / fall(ARROW_S)
}

/// Draws the attack itself on its way in. The side an arrow comes from is not read, so it is drawn from the nearer one.
fn weapon(ui: &Ui, hazard: &Hazard, spot: Rect, window: Rect) {
    let left = hazard.eta.unwrap_or(0.0);
    let land = Pos2::new(spot.center().x, spot.top());
    let line = Stroke::new(4.0, colour(hazard.kind));
    match hazard.kind {
        HazardKind::Arrow => {
            let start = if land.x < window.center().x { window.left() } else { window.right() };
            let place = |flown: f32| Pos2::new(start + (land.x - start) * flown / ARROW_S, land.y - arc(flown) * (SKY - 40.0));
            let flown = (ARROW_S - left).clamp(0.0, ARROW_S);
            let (tip, before) = (place(flown), place(flown - 0.02));
            let heading = (tip - before).normalized();
            ui.painter().arrow(tip - heading * WEAPON, heading * WEAPON, line);
        }
        HazardKind::Spear | HazardKind::Star if left < SPEAR_FALL_S => {
            let tip = land - vec2(0.0, (SKY - 40.0) * left / SPEAR_FALL_S);
            ui.painter().arrow(tip - vec2(0.0, WEAPON), vec2(0.0, WEAPON), line);
        }
        HazardKind::Sword => {
            // It stands over its spot, then swings down to the side.
            let turn = (1.0 - left / SWING_S).clamp(0.0, 1.0) * 2.1;
            let grip = land - vec2(0.0, 6.0);
            ui.painter().line_segment([grip, grip + vec2(turn.sin(), -turn.cos()) * WEAPON], line);
        }
        _ => {}
    }
}

fn draw(ui: &Ui, bars: &ReelBars, head: &str) {
    let area = ui.max_rect().shrink(MARGIN);
    let track = Rect::from_min_size(Pos2::new(area.left(), area.top() + SKY), vec2(area.width(), TRACK_HEIGHT));
    let x = |share: f32| track.left() + share.clamp(0.0, 1.0) * track.width();
    let paint = ui.painter();
    paint.rect_stroke(track, 4.0, Stroke::new(1.0, theme::outline()), StrokeKind::Inside);
    let (left, right) = (bars.bar_center - bars.bar_width / 2.0, bars.bar_center + bars.bar_width / 2.0);
    let bar = Rect::from_min_max(Pos2::new(x(left), track.top()), Pos2::new(x(right), track.bottom()));
    let on_fish = (left..=right).contains(&bars.fish);
    let bar_colour = if on_fish { Color32::from_rgb(70, 170, 100) } else { Color32::from_gray(120) };
    paint.rect_filled(bar, 4.0, bar_colour);
    for hazard in &bars.hazards {
        let spot = Rect::from_min_max(Pos2::new(x(hazard.x), track.top()), Pos2::new(x(hazard.x + hazard.width), track.bottom()));
        let paint_with = colour(hazard.kind);
        paint.rect_filled(spot, 2.0, paint_with.gamma_multiply(0.45));
        paint.rect_stroke(spot, 2.0, Stroke::new(1.5, paint_with), StrokeKind::Inside);
        weapon(ui, hazard, spot, ui.max_rect());
    }
    let fish = [Pos2::new(x(bars.fish), track.top() - 6.0), Pos2::new(x(bars.fish), track.bottom() + 6.0)];
    paint.line_segment(fish, Stroke::new(4.0, theme::white()));
    let font = FontId::proportional(theme::TITLE);
    paint.text(area.left_top(), Align2::LEFT_TOP, head, font.clone(), theme::text());
    let mut at = Pos2::new(area.left(), track.bottom() + 16.0);
    for hazard in &bars.hazards {
        let drawn = paint.text(at, Align2::LEFT_TOP, attack_line(hazard, bars), font.clone(), colour(hazard.kind));
        at.x = drawn.right() + 24.0;
    }
}

impl eframe::App for LiveApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reel_and_its_attacks_are_drawn() {
        let sword = Hazard { x: 0.45, width: 0.1, eta: Some(0.62), kind: HazardKind::Sword };
        let arrow = Hazard { x: 0.9, width: 0.05, eta: None, kind: HazardKind::Arrow };
        let bars = ReelBars { fish: 0.5, bar_center: 0.5, bar_width: 0.3, known_destination: None, beams: None, hazards: vec![sword, arrow], notes: Vec::new(), resonance: false };
        let text = crate::ui::headless_text(|ui| draw(ui, &bars, &reel_head(&bars, Some(41.6))));
        for wanted in ["Progress 42%", "in the bar", "Boss sword 0.6 s, ON THE BAR", "Boss arrow now"] {
            assert!(text.contains(wanted), "{wanted} is not in {text}");
        }
    }

    #[test]
    fn an_arrow_lands_on_the_track_and_not_before() {
        assert!(arc(0.0) > 0.8 && arc(ARROW_PEAK_S) == 1.0 && arc(ARROW_S) == 0.0 && arc(0.6) > 0.3);
    }

    #[test]
    fn a_demo_file_is_played_over_and_over() {
        let demo = Demo::parse("head\n0.0,0.5,0.5,0.3,0,0.5,,0,,0,0,0.0\n1.0,0.6,0.2,0.3,1,0.5,,0,0.45:0.1:0.62:Sword|0.9:0.05:0.1:Arrow,3,1,3.5\n2.0,0.7,0.5,0.3,0,0.5,,0,,3,1,3.5").unwrap();
        assert_eq!((demo.frame(0.5).bars.fish, demo.frame(1.5).bars.fish, demo.frame(2.5).bars.fish), (0.5, 0.6, 0.5));
        let second = demo.frame(1.5);
        assert_eq!((second.landed, second.hits, second.lost, second.bars.hazards.len()), (3, 1, 3.5, 2));
        assert_eq!(second.bars.hazards[0].kind, HazardKind::Sword);
        assert!(Demo::parse("head").is_err() && Demo::parse("head\n1,2").is_err());
    }
}
