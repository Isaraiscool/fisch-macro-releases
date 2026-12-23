// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The maths of the auto harpoon: a point in the world to a point on the screen, where a moving fish will be
//! a moment from now, and which of the fish on screen to shoot at. Nothing here reads memory or sends input.

use std::time::{Duration, Instant};

/// A point is behind the camera, or too close to the lens to project, when the matrix gives it a w this small.
const W_MIN: f32 = 0.1;
/// The fastest a fish is taken to swim, in studs per second. A faster reading is a jump, not a swim.
const MAX_SPEED_STUDS_PER_S: f32 = 20.0;
/// Two samples further apart than this say nothing about how fast the fish moves now.
const SAMPLE_SPAN_MAX: Duration = Duration::from_millis(500);
/// A fish this close to the edge of the viewport is not picked, in viewport pixels.
const EDGE_MARGIN_PX: f32 = 40.0;
/// Distances from the player are counted in steps this big, in studs: two fish in the same step are equally near.
const DISTANCE_TIE_STUDS: f32 = 1.0;

/// Where a fish was at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// The world position in studs.
    pub position: [f32; 3],
    pub at: Instant,
}

/// The viewport (GUI pixel) position of a world point, from the renderer's row-major view-projection matrix.
/// None for a point behind the camera or one that does not come out as a finite pixel.
pub fn project(matrix: &[f32; 16], point: [f32; 3], viewport: (f32, f32)) -> Option<(f32, f32)> {
    let [x, y, z] = point;
    let m = matrix;
    let w = m[12] * x + m[13] * y + m[14] * z + m[15];
    if w.is_nan() || w <= W_MIN {
        return None;
    }
    let nx = (m[0] * x + m[1] * y + m[2] * z + m[3]) / w;
    let ny = (m[4] * x + m[5] * y + m[6] * z + m[7]) / w;
    let screen = ((nx + 1.0) / 2.0 * viewport.0, (1.0 - ny) / 2.0 * viewport.1);
    (screen.0.is_finite() && screen.1.is_finite()).then_some(screen)
}

/// Where the fish will be `ahead` after `now`, taking it to keep the velocity it had between `prev` and `now`.
/// The velocity is capped at 20 studs per second. With two samples at the same time, out of order, or more
/// than 500 ms apart there is no velocity and the fish is taken to stay where it is.
pub fn lead(prev: Sample, now: Sample, ahead: Duration) -> [f32; 3] {
    let span = now.at.saturating_duration_since(prev.at);
    if span.is_zero() || span > SAMPLE_SPAN_MAX {
        return now.position;
    }
    let seconds = span.as_secs_f32();
    let mut velocity = [0.0; 3];
    for axis in 0..3 {
        velocity[axis] = (now.position[axis] - prev.position[axis]) / seconds;
    }
    let speed = velocity.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !speed.is_finite() {
        return now.position;
    }
    let scale = if speed > MAX_SPEED_STUDS_PER_S { MAX_SPEED_STUDS_PER_S / speed } else { 1.0 };
    let ahead = ahead.as_secs_f32();
    let mut led = now.position;
    for axis in 0..3 {
        led[axis] += velocity[axis] * scale * ahead;
    }
    led
}

/// The index of the screen point to shoot at: the one nearest the centre of the viewport among those inside it
/// shrunk by 40 px on every side. None when no point is inside.
pub fn pick(candidates: &[(f32, f32)], viewport: (f32, f32)) -> Option<usize> {
    candidates
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, point)| inside(point, viewport))
        .min_by(|&(_, a), &(_, b)| from_centre(a, viewport).total_cmp(&from_centre(b, viewport)))
        .map(|(index, _)| index)
}

/// The index of the screen point to shoot at when each one's distance from the player is known (in studs, in
/// the same order): the nearest fish among those inside the viewport shrunk by 40 px on every side. Distances
/// are counted in whole studs: fish in the same stud count as equally near, and of those the one nearest the
/// centre is taken. A
/// point without a distance, or with one that is not a number, comes after every point with one.
pub fn pick_nearest(candidates: &[(f32, f32)], distances: &[f32], viewport: (f32, f32)) -> Option<usize> {
    // Distances in whole steps of a stud, so near-equal ones fall in the same step and the order is total.
    let step = |index: usize| distances.get(index).filter(|d| d.is_finite()).map_or(i64::MAX, |d| (d / DISTANCE_TIE_STUDS).floor() as i64);
    candidates
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, point)| inside(point, viewport))
        .min_by(|&(i, a), &(j, b)| step(i).cmp(&step(j)).then(from_centre(a, viewport).total_cmp(&from_centre(b, viewport))))
        .map(|(index, _)| index)
}

/// The index of the screen point to shoot at when the rarest fish is wanted: among the points inside the viewport
/// shrunk by 40 px on every side, the one with the highest `ranks` value (higher is rarer, in the same order as
/// the points). Equally rare fish go to the nearest by `distances`, as `pick_nearest` counts it, and then to the
/// one nearest the centre; `distances` may be empty when the player's place cannot be read.
pub fn pick_rarest(candidates: &[(f32, f32)], ranks: &[usize], distances: &[f32], viewport: (f32, f32)) -> Option<usize> {
    let rank = |index: usize| ranks.get(index).copied().unwrap_or(0);
    let top = candidates.iter().copied().enumerate().filter(|&(_, point)| inside(point, viewport)).map(|(index, _)| rank(index)).max()?;
    // Only the rarest are left in the running; the rest of the list keeps its place so the indexes still match.
    let rarest: Vec<(f32, f32)> =
        candidates.iter().enumerate().map(|(index, &point)| if rank(index) == top { point } else { (f32::NAN, f32::NAN) }).collect();
    pick_nearest(&rarest, distances, viewport)
}

/// The point is inside the viewport shrunk by the edge margin.
fn inside((x, y): (f32, f32), viewport: (f32, f32)) -> bool {
    x >= EDGE_MARGIN_PX && x <= viewport.0 - EDGE_MARGIN_PX && y >= EDGE_MARGIN_PX && y <= viewport.1 - EDGE_MARGIN_PX
}

/// The squared distance of a point from the viewport's centre.
fn from_centre((x, y): (f32, f32), viewport: (f32, f32)) -> f32 {
    (x - viewport.0 / 2.0).powi(2) + (y - viewport.1 / 2.0).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: (f32, f32) = (1000.0, 500.0);

    /// A camera at the origin looking down +z: x and y are divided by the depth, which is w.
    fn matrix() -> [f32; 16] {
        let mut m = [0.0; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[14] = 1.0;
        m
    }

    fn sample(x: f32, at: Instant) -> Sample {
        Sample { position: [x, 0.0, 10.0], at }
    }

    #[test]
    fn a_point_straight_ahead_lands_on_the_centre_column() {
        let (x, y) = project(&matrix(), [0.0, 0.0, 10.0], VIEWPORT).expect("a point");
        assert_eq!((x, y), (500.0, 250.0));
        let (right, up) = project(&matrix(), [1.0, 1.0, 10.0], VIEWPORT).expect("a point");
        assert!(right > 500.0 && up < 250.0, "right is more x, up is less y");
    }

    #[test]
    fn a_point_behind_the_camera_has_no_place_on_screen() {
        assert_eq!(project(&matrix(), [0.0, 0.0, -10.0], VIEWPORT), None);
        assert_eq!(project(&matrix(), [0.0, 0.0, 0.05], VIEWPORT), None);
        assert_eq!(project(&matrix(), [f32::NAN, 0.0, 10.0], VIEWPORT), None);
    }

    #[test]
    fn the_lead_is_the_position_plus_velocity_times_the_time_ahead() {
        let start = Instant::now();
        let led = lead(sample(0.0, start), sample(1.0, start + Duration::from_millis(200)), Duration::from_millis(250));
        assert!((led[0] - (1.0 + 5.0 * 0.25)).abs() < 1e-4, "5 studs/s for 250 ms: {led:?}");
        assert_eq!((led[1], led[2]), (0.0, 10.0));
    }

    #[test]
    fn a_stale_or_instant_pair_of_samples_gives_no_lead() {
        let start = Instant::now();
        let ahead = Duration::from_millis(250);
        assert_eq!(lead(sample(0.0, start), sample(1.0, start + Duration::from_millis(501)), ahead), [1.0, 0.0, 10.0]);
        assert_eq!(lead(sample(0.0, start), sample(1.0, start), ahead), [1.0, 0.0, 10.0]);
        assert_eq!(lead(sample(0.0, start + Duration::from_millis(100)), sample(1.0, start), ahead), [1.0, 0.0, 10.0]);
    }

    #[test]
    fn the_speed_is_capped() {
        let start = Instant::now();
        let led = lead(sample(0.0, start), sample(100.0, start + Duration::from_millis(100)), Duration::from_secs(1));
        assert!((led[0] - 120.0).abs() < 1e-3, "20 studs in the second ahead: {led:?}");
    }

    #[test]
    fn the_point_nearest_the_centre_is_picked() {
        let points = [(100.0, 100.0), (520.0, 260.0), (900.0, 400.0)];
        assert_eq!(pick(&points, VIEWPORT), Some(1));
        assert_eq!(pick(&[], VIEWPORT), None);
    }

    #[test]
    fn the_nearest_fish_is_picked_and_a_tie_goes_to_the_one_nearer_the_centre() {
        let points = [(520.0, 260.0), (900.0, 400.0), (100.0, 100.0)];
        assert_eq!(pick_nearest(&points, &[30.0, 12.0, 50.0], VIEWPORT), Some(1));
        assert_eq!(pick_nearest(&points, &[12.4, 12.0, 50.0], VIEWPORT), Some(0), "in the same stud: the centre decides");
        assert_eq!(pick_nearest(&points, &[f32::NAN, 40.0, 50.0], VIEWPORT), Some(1));
        assert_eq!(pick_nearest(&[(10.0, 250.0), (600.0, 250.0)], &[1.0, 90.0], VIEWPORT), Some(1), "the edge margin still applies");
        assert_eq!(pick_nearest(&[], &[], VIEWPORT), None);
    }

    #[test]
    fn the_rarest_point_is_picked_even_when_farther_and_ties_go_to_the_nearest() {
        let points = [(400.0, 250.0), (600.0, 250.0), (700.0, 250.0)];
        assert_eq!(pick_rarest(&points, &[1, 4, 1], &[5.0, 80.0, 2.0], VIEWPORT), Some(1), "the rarer one, though farthest");
        assert_eq!(pick_rarest(&points, &[4, 4, 1], &[30.0, 12.0, 1.0], VIEWPORT), Some(1), "equally rare: the nearer one");
        assert_eq!(pick_rarest(&points, &[4, 1, 4], &[], VIEWPORT), Some(0), "no distances: the one nearest the centre");
        assert_eq!(pick_rarest(&[(10.0, 250.0), (600.0, 250.0)], &[9, 1], &[1.0, 1.0], VIEWPORT), Some(1), "the edge margin still applies");
        assert_eq!(pick_rarest(&[], &[], &[], VIEWPORT), None);
    }

    #[test]
    fn a_fish_at_the_edge_is_not_picked() {
        let points = [(10.0, 250.0), (990.0, 250.0), (500.0, 5.0), (500.0, 495.0)];
        assert_eq!(pick(&points, VIEWPORT), None);
        let with_one_inside = [(10.0, 250.0), (900.0, 450.0)];
        assert_eq!(pick(&with_one_inside, VIEWPORT), Some(1));
    }
}
