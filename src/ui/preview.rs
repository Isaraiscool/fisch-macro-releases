// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The bar preview: a thin strip with the fish, the player bar, the predicted landing point
//! and the Noiseform target zone. `layout` is pure, so the geometry is tested.

use super::theme;
use crate::fishing::ReelView;
use crate::reel::BeamSnapshot;
use eframe::egui::{self, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

pub const STRIP_HEIGHT: f32 = 22.0;
const FISH_WIDTH: f32 = 3.0;
const INSET: f32 = 3.0;
const DASH: f32 = 3.0;
const GAP: f32 = 3.0;

/// A stretch of the strip, in points from its left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub left: f32,
    pub right: f32,
}

/// What the strip shows: the reel as track fractions, plus the Noiseform zones as (left edge, width).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewView {
    pub reel: ReelView,
    pub zones: Vec<(f32, f32)>,
}

/// Where each mark sits on a strip, in points from its left edge.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewShapes {
    pub fish: f32,
    pub bar: Span,
    pub landing: f32,
    pub zones: Vec<Span>,
}

/// Maps track fractions onto a strip `strip_width` points wide. Everything is clamped to the strip.
pub fn layout(view: &PreviewView, strip_width: f32) -> PreviewShapes {
    let at = |fraction: f32| fraction_or_zero(fraction) * strip_width;
    let span = |left: f32, width: f32| Span { left: at(left), right: at(left + width) };
    let half = view.reel.bar_width / 2.0;
    PreviewShapes {
        fish: at(view.reel.fish),
        bar: span(view.reel.bar_center - half, view.reel.bar_width),
        landing: at(view.reel.destination),
        zones: view
            .zones
            .iter()
            .map(|&(left, width)| span(left, width))
            .filter(|zone| zone.right > zone.left)
            .collect(),
    }
}

fn fraction_or_zero(fraction: f32) -> f32 {
    if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 }
}

/// The zones to outline: the one whose symbol was announced, or all of them when none matches.
pub fn target_zones(beams: &BeamSnapshot, wanted: Option<u64>) -> Vec<(f32, f32)> {
    let all = || beams.zones.iter().map(|zone| (zone.x, zone.width));
    let matching: Vec<(f32, f32)> = beams
        .zones
        .iter()
        .filter(|zone| Some(zone.symbol) == wanted)
        .map(|zone| (zone.x, zone.width))
        .collect();
    if matching.is_empty() { all().collect() } else { matching }
}

/// Draws the strip. With no reel on screen only the outline is drawn.
pub fn show(ui: &mut egui::Ui, view: Option<&PreviewView>) {
    let size = Vec2::new(ui.available_width(), STRIP_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let radius = CornerRadius::same(theme::CORNER_RADIUS);
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, theme::outline()), StrokeKind::Inside);
    let Some(view) = view else { return };
    let inner = rect.shrink(INSET);
    let shapes = layout(view, inner.width());
    let painter = ui.painter().with_clip_rect(inner);
    let column = |x: f32| [Pos2::new(inner.left() + x, inner.top()), Pos2::new(inner.left() + x, inner.bottom())];
    let block = |span: Span| Rect::from_x_y_ranges(inner.left() + span.left..=inner.left() + span.right, inner.y_range());
    let dashed = Stroke::new(1.0, theme::preview_mark());
    for zone in &shapes.zones {
        painter.extend(dashed_outline(block(*zone), dashed));
    }
    painter.rect_stroke(block(shapes.bar), CornerRadius::same(2), Stroke::new(1.0, theme::preview_bar()), StrokeKind::Inside);
    painter.extend(Shape::dashed_line(&column(shapes.landing), dashed, DASH, GAP));
    let fish = Rect::from_center_size(
        Pos2::new(inner.left() + shapes.fish, inner.center().y),
        Vec2::new(FISH_WIDTH, inner.height()),
    );
    painter.rect_filled(fish, CornerRadius::same(1), theme::white());
}

fn dashed_outline(rect: Rect, stroke: Stroke) -> Vec<Shape> {
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
    Shape::dashed_line(&corners, stroke, DASH, GAP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reel::BeamZone;

    fn view(fish: f32, bar_center: f32, destination: f32) -> PreviewView {
        PreviewView { reel: ReelView { fish, bar_center, bar_width: 0.3, destination }, zones: Vec::new() }
    }

    #[test]
    fn marks_sit_at_their_track_fractions() {
        let shapes = layout(&view(0.25, 0.5, 0.75), 200.0);
        assert_eq!(shapes.fish, 50.0);
        assert_eq!(shapes.landing, 150.0);
        assert!((shapes.bar.left - 70.0).abs() < 1e-3);
        assert!((shapes.bar.right - 130.0).abs() < 1e-3);
    }

    #[test]
    fn marks_are_clamped_to_the_strip() {
        let shapes = layout(&view(-0.4, 0.95, 1.6), 100.0);
        assert_eq!(shapes.fish, 0.0);
        assert_eq!(shapes.landing, 100.0);
        assert_eq!(shapes.bar.right, 100.0);
        assert!((shapes.bar.left - 80.0).abs() < 1e-3);
    }

    #[test]
    fn a_value_that_is_not_a_number_goes_to_the_left_edge() {
        let shapes = layout(&view(f32::NAN, 0.5, f32::INFINITY), 100.0);
        assert_eq!(shapes.fish, 0.0);
        assert_eq!(shapes.landing, 0.0);
    }

    #[test]
    fn zones_are_clamped_and_empty_ones_dropped() {
        let mut input = view(0.5, 0.5, 0.5);
        input.zones = vec![(0.9, 0.2), (1.2, 0.1), (0.1, 0.2)];
        let shapes = layout(&input, 100.0);
        assert_eq!(shapes.zones.len(), 2);
        assert_eq!(shapes.zones[0], Span { left: 90.0, right: 100.0 });
        assert!((shapes.zones[1].right - 30.0).abs() < 1e-3);
    }

    #[test]
    fn the_announced_zone_is_the_target() {
        let zones = vec![BeamZone { x: 0.1, width: 0.2, symbol: 1 }, BeamZone { x: 0.6, width: 0.2, symbol: 2 }];
        let beams = BeamSnapshot { warnings: Vec::new(), zones, lasers: false };
        assert_eq!(target_zones(&beams, Some(2)), vec![(0.6, 0.2)]);
        assert_eq!(target_zones(&beams, None).len(), 2);
        assert_eq!(target_zones(&beams, Some(9)).len(), 2);
    }
}
