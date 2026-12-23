// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! Pixel arithmetic: Roblox GUI pixels to screen pixels, and screen pixels to the scale `SendInput` wants.

/// The top of the scale `SendInput` uses for absolute moves.
const ABSOLUTE_MAX: i64 = 65_535;

/// A pixel on the virtual desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

/// A rectangle on the virtual desktop: its top-left corner and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Maps a point in Roblox GUI pixels to the screen. The GUI lives in a viewport of the size read from memory,
/// which may differ from the size of the window's client area.
pub fn gui_to_screen(point: (f32, f32), client: ClientRect, viewport: (f32, f32)) -> Option<ScreenPoint> {
    let x = scale_axis(point.0, client.w, viewport.0)?;
    let y = scale_axis(point.1, client.h, viewport.1)?;
    Some(ScreenPoint { x: client.x.saturating_add(x), y: client.y.saturating_add(y) })
}

/// One axis of `gui_to_screen`, without the client origin.
fn scale_axis(gui: f32, client_side: i32, viewport_side: f32) -> Option<i32> {
    let usable = gui.is_finite() && viewport_side.is_finite() && viewport_side > 0.0 && client_side > 0;
    if !usable {
        return None;
    }
    let scaled = f64::from(gui) * f64::from(client_side) / f64::from(viewport_side);
    Some(scaled.round() as i32)
}

pub fn client_centre(client: ClientRect) -> ScreenPoint {
    ScreenPoint { x: client.x + client.w / 2, y: client.y + client.h / 2 }
}

/// Left and top edges are inside, right and bottom edges are outside.
pub fn contains(client: ClientRect, point: ScreenPoint) -> bool {
    inside_span(point.x, client.x, client.w) && inside_span(point.y, client.y, client.h)
}

fn inside_span(value: i32, start: i32, length: i32) -> bool {
    let (value, start, length) = (i64::from(value), i64::from(start), i64::from(length));
    value >= start && value < start + length
}

/// Converts a screen point to the 0 to 65535 scale of an absolute move across the virtual desktop.
pub fn to_absolute(point: ScreenPoint, virtual_screen: ClientRect) -> (i32, i32) {
    let x = absolute_axis(point.x, virtual_screen.x, virtual_screen.w);
    let y = absolute_axis(point.y, virtual_screen.y, virtual_screen.h);
    (x, y)
}

fn absolute_axis(value: i32, origin: i32, span: i32) -> i32 {
    let divisor = (i64::from(span) - 1).max(1);
    let scaled = (i64::from(value) - i64::from(origin)) * ABSOLUTE_MAX / divisor;
    scaled.clamp(0, ABSOLUTE_MAX) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> ClientRect {
        ClientRect { x, y, w, h }
    }

    fn at(x: i32, y: i32) -> ScreenPoint {
        ScreenPoint { x, y }
    }

    #[test]
    fn a_client_the_size_of_the_viewport_maps_one_to_one() {
        let mapped = gui_to_screen((1280.0, 720.0), rect(0, 0, 2560, 1440), (2560.0, 1440.0));
        assert_eq!(mapped, Some(at(1280, 720)));
    }

    #[test]
    fn the_client_origin_is_added() {
        let client = rect(100, 50, 2560, 1600);
        let viewport = (2560.0, 1600.0);
        assert_eq!(gui_to_screen((10.0, 20.0), client, viewport), Some(at(110, 70)));
        assert_eq!(gui_to_screen((2560.0, 1600.0), client, viewport), Some(at(2660, 1650)));
    }

    #[test]
    fn a_smaller_client_scales_the_point_down() {
        let mapped = gui_to_screen((1280.0, 720.0), rect(0, 0, 1280, 720), (2560.0, 1440.0));
        assert_eq!(mapped, Some(at(640, 360)));
    }

    #[test]
    fn nonsense_sizes_and_points_map_to_nothing() {
        let client = rect(0, 0, 2560, 1440);
        let point = (10.0, 10.0);
        for viewport in [(0.0, 1440.0), (2560.0, -1.0), (f32::NAN, 1440.0), (f32::INFINITY, 1440.0)] {
            assert_eq!(gui_to_screen(point, client, viewport), None, "viewport {viewport:?}");
        }
        assert_eq!(gui_to_screen((f32::NAN, 10.0), client, (2560.0, 1440.0)), None);
        assert_eq!(gui_to_screen(point, rect(0, 0, 0, 1440), (2560.0, 1440.0)), None);
    }

    #[test]
    fn the_centre_is_the_origin_plus_half_the_size() {
        assert_eq!(client_centre(rect(100, 50, 2560, 1440)), at(1380, 770));
    }

    #[test]
    fn contains_takes_the_near_edges_and_not_the_far_ones() {
        let client = rect(10, 10, 100, 50);
        assert!(contains(client, at(10, 10)));
        assert!(contains(client, at(109, 59)));
        assert!(!contains(client, at(110, 59)));
        assert!(!contains(client, at(109, 60)));
        assert!(!contains(client, at(9, 10)));
    }

    #[test]
    fn an_empty_rectangle_contains_nothing() {
        assert!(!contains(rect(0, 0, 0, 0), at(0, 0)));
    }

    #[test]
    fn absolute_moves_span_the_whole_virtual_desktop() {
        let desktop = rect(-1920, 0, 4480, 1440);
        assert_eq!(to_absolute(at(-1920, 0), desktop), (0, 0));
        assert_eq!(to_absolute(at(2559, 1439), desktop), (65535, 65535));
        assert_eq!(to_absolute(at(0, 0), desktop).0, 28092);
    }

    #[test]
    fn absolute_moves_are_clamped_to_the_scale() {
        assert_eq!(to_absolute(at(5000, -5), rect(0, 0, 1920, 1080)), (65535, 0));
        assert_eq!(to_absolute(at(3, 3), rect(0, 0, 0, 0)), (65535, 65535));
    }
}
