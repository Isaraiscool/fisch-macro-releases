// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! The only place that sends mouse and keyboard events, and a latch that knows whether the left button is down.

use crate::coords::{self, ClientRect, ScreenPoint};
use crate::win32::{self, Input, InputData, KeybdInput, MouseInput};
use std::fmt;
use std::mem::size_of;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum InputError {
    /// `SendInput` took fewer events than it was given. The number is `GetLastError`.
    Refused(u32),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::Refused(code) => write!(f, "Windows refused the input (error {code})"),
        }
    }
}

/// The keys the macro presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Backslash,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    T,
    /// The ` key. Only the dev `poke` command sends it.
    #[cfg_attr(not(feature = "dev-tools"), allow(dead_code))]
    Backquote,
    /// Opens the inventory in Fisch.
    G,
    /// Talks to an NPC through its proximity prompt.
    E,
    /// One of the two keys of the Nuke minigame (E is the other).
    Q,
    #[cfg_attr(not(feature = "dev-tools"), allow(dead_code))]
    Backspace,
    /// Left Ctrl. Only held for Ctrl+A in a focused search box.
    Ctrl,
    /// Only pressed with Ctrl held, to select a search box's text.
    A,
}

impl Key {
    /// The key's scan code (set 1, US layout). Roblox reads physical keys.
    /// The number key that picks hotbar slot `slot` (1 to 9), or None for any other number.
    pub fn digit(slot: usize) -> Option<Key> {
        const DIGITS: [Key; 9] =
            [Key::Digit1, Key::Digit2, Key::Digit3, Key::Digit4, Key::Digit5, Key::Digit6, Key::Digit7, Key::Digit8, Key::Digit9];
        slot.checked_sub(1).and_then(|index| DIGITS.get(index)).copied()
    }

    pub(crate) fn scan_code(self) -> u16 {
        match self {
            Key::Enter => 0x1C,
            Key::Backslash => 0x2B,
            Key::Digit1 => 0x02,
            Key::Digit2 => 0x03,
            Key::Digit3 => 0x04,
            Key::Digit4 => 0x05,
            Key::Digit5 => 0x06,
            Key::Digit6 => 0x07,
            Key::Digit7 => 0x08,
            Key::Digit8 => 0x09,
            Key::Digit9 => 0x0A,
            Key::T => 0x14,
            Key::Backquote => 0x29,
            Key::G => 0x22,
            Key::E => 0x12,
            Key::Q => 0x10,
            Key::Backspace => 0x0E,
            Key::Ctrl => 0x1D,
            Key::A => 0x1E,
        }
    }
}

pub trait InputSink {
    fn mouse_left_down(&mut self) -> Result<(), InputError>;
    fn mouse_left_up(&mut self) -> Result<(), InputError>;
    fn tap_key(&mut self, key: Key) -> Result<(), InputError>;
    /// Presses a key and leaves it down until `key_up`. A sink that cannot hold keys taps it instead.
    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        self.tap_key(key)
    }
    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        let _ = key;
        Ok(())
    }
    fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError>;
    /// Moves the cursor to `to` through the points between, over `GLIDE`: Roblox can miss a cursor that jumps onto
    /// a button. Used before a click, never while reeling. A sink that cannot glide jumps.
    fn glide_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        self.move_cursor(to)
    }
    /// Ctrl+A: selects all the text in the focused text box. Ctrl is let go even when A fails.
    fn select_all(&mut self) -> Result<(), InputError> {
        self.key_down(Key::Ctrl)?;
        let pressed = self.tap_key(Key::A);
        self.key_up(Key::Ctrl)?;
        pressed
    }
    /// Types `text` into the focused text box. Only lowercase letters, digits and spaces; anything else is refused.
    fn type_text(&mut self, text: &str) -> Result<(), InputError> {
        let _ = text;
        Ok(())
    }
}

/// What the macro believes about the left button. The belief changes only after the sink accepted the event.
#[derive(Default)]
pub struct MouseLatch {
    /// Since when the button is believed down.
    down_since: Option<Instant>,
    /// When the button last went down or up.
    changed_at: Option<Instant>,
    /// When the button last went down.
    pressed_at: Option<Instant>,
    /// Shortest time between two presses, when presses are capped.
    press_gap: Option<Duration>,
}

impl MouseLatch {
    /// Caps presses to one per `gap`, or lifts the cap.
    pub fn set_press_gap(&mut self, gap: Option<Duration>) {
        self.press_gap = gap;
    }

    /// Presses the button if it is up, `throttle` has passed since the last change and, when presses are
    /// capped, the last press was at least the press gap ago.
    pub fn hold(&mut self, now: Instant, throttle: Duration, sink: &mut dyn InputSink) -> Result<(), InputError> {
        let too_soon = self.pressed_at.zip(self.press_gap).is_some_and(|(pressed, gap)| now.saturating_duration_since(pressed) < gap);
        if self.is_holding() || self.is_throttled(now, throttle) || too_soon {
            return Ok(());
        }
        sink.mouse_left_down()?;
        self.down_since = Some(now);
        self.changed_at = Some(now);
        self.pressed_at = Some(now);
        Ok(())
    }

    /// Lets the button go if it is down and `throttle` has passed since the last change.
    pub fn release(&mut self, now: Instant, throttle: Duration, sink: &mut dyn InputSink) -> Result<(), InputError> {
        if !self.is_holding() || self.is_throttled(now, throttle) {
            return Ok(());
        }
        self.force_release(now, sink)
    }

    /// Sends mouse up whatever the latch believes, and at once.
    pub fn force_release(&mut self, now: Instant, sink: &mut dyn InputSink) -> Result<(), InputError> {
        sink.mouse_left_up()?;
        self.down_since = None;
        self.changed_at = Some(now);
        Ok(())
    }

    /// Lets the button go once it has been down for `limit`.
    pub fn enforce_max_hold(&mut self, now: Instant, limit: Duration, sink: &mut dyn InputSink) -> Result<(), InputError> {
        match self.down_since {
            Some(since) if now.saturating_duration_since(since) >= limit => self.force_release(now, sink),
            _ => Ok(()),
        }
    }

    pub fn is_holding(&self) -> bool {
        self.down_since.is_some()
    }

    fn is_throttled(&self, now: Instant, throttle: Duration) -> bool {
        self.changed_at.is_some_and(|changed| now.saturating_duration_since(changed) < throttle)
    }
}

/// Sends real input with `SendInput`.
pub struct SendInputSink;

impl InputSink for SendInputSink {
    fn mouse_left_down(&mut self) -> Result<(), InputError> {
        send(&[mouse_event(win32::MOUSEEVENTF_LEFTDOWN, (0, 0))])
    }

    fn mouse_left_up(&mut self) -> Result<(), InputError> {
        send(&[mouse_event(win32::MOUSEEVENTF_LEFTUP, (0, 0))])
    }

    fn tap_key(&mut self, key: Key) -> Result<(), InputError> {
        let scan = key.scan_code();
        send(&[key_event(scan, 0), key_event(scan, win32::KEYEVENTF_KEYUP)])
    }

    fn key_down(&mut self, key: Key) -> Result<(), InputError> {
        send(&[key_event(key.scan_code(), 0)])
    }

    fn key_up(&mut self, key: Key) -> Result<(), InputError> {
        send(&[key_event(key.scan_code(), win32::KEYEVENTF_KEYUP)])
    }

    fn move_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        let flags = win32::MOUSEEVENTF_MOVE | win32::MOUSEEVENTF_ABSOLUTE | win32::MOUSEEVENTF_VIRTUALDESK;
        send(&[mouse_event(flags, coords::to_absolute(to, virtual_screen()))])
    }

    fn glide_cursor(&mut self, to: ScreenPoint) -> Result<(), InputError> {
        let mut from = win32::Point { x: 0, y: 0 };
        if unsafe { win32::GetCursorPos(&mut from) } == 0 {
            return self.move_cursor(to);
        }
        for point in glide_points(ScreenPoint { x: from.x, y: from.y }, to) {
            self.move_cursor(point)?;
            std::thread::sleep(GLIDE / GLIDE_STEPS as u32);
        }
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), InputError> {
        type_text(text)
    }
}

/// How long the cursor takes to travel to a button, and in how many steps. The waits before a click allow for it.
const GLIDE: std::time::Duration = std::time::Duration::from_millis(80);
const GLIDE_STEPS: i32 = 10;

/// How far a cursor that is on its target already moves off before it comes back.
const STEP_OFF: i32 = 60;

/// The points of a glide: it starts and ends softly and the last point is `to` itself. A cursor that is there already
/// goes off and comes back: a button that missed the first click keeps missing it until the cursor enters it anew
/// (8 of 10 such retries failed in the logs of 2026-12-21).
fn glide_points(from: ScreenPoint, to: ScreenPoint) -> Vec<ScreenPoint> {
    if (from.x - to.x).abs() <= GLIDE_STEPS && (from.y - to.y).abs() <= GLIDE_STEPS {
        let half = GLIDE_STEPS / 2;
        let off = |step: i32| (half - (step - half).abs()) * STEP_OFF / half;
        return (1..=GLIDE_STEPS).map(|step| ScreenPoint { x: to.x - off(step), y: to.y - off(step) }).collect();
    }
    let along = |a: i32, b: i32, t: f32| a + ((b - a) as f32 * t * t * (3.0 - 2.0 * t)).round() as i32;
    let steps = (1..=GLIDE_STEPS).map(|step| step as f32 / GLIDE_STEPS as f32);
    steps.map(|t| ScreenPoint { x: along(from.x, to.x, t), y: along(from.y, to.y, t) }).collect()
}

/// The set-1 scan code of a lowercase letter, digit or space on a US keyboard.
pub fn letter_scan_code(c: char) -> Option<u16> {
    const ROWS: [(&str, u16); 4] = [("1234567890", 0x02), ("qwertyuiop", 0x10), ("asdfghjkl", 0x1E), ("zxcvbnm", 0x2C)];
    if c == ' ' {
        return Some(0x39);
    }
    ROWS.iter().find_map(|(row, first)| row.find(c).map(|index| first + index as u16))
}

/// Types plain lowercase text, letters, digits and spaces only, as physical key taps.
pub fn type_text(text: &str) -> Result<(), InputError> {
    for c in text.chars() {
        let scan = letter_scan_code(c.to_ascii_lowercase()).ok_or(InputError::Refused(0))?;
        send(&[key_event(scan, 0), key_event(scan, win32::KEYEVENTF_KEYUP)])?;
        // 100 ms a key, so Roblox takes every letter.
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(())
}

/// The rectangle that covers every monitor.
fn virtual_screen() -> ClientRect {
    let metric = |index| unsafe { win32::GetSystemMetrics(index) };
    ClientRect {
        x: metric(win32::SM_XVIRTUALSCREEN),
        y: metric(win32::SM_YVIRTUALSCREEN),
        w: metric(win32::SM_CXVIRTUALSCREEN),
        h: metric(win32::SM_CYVIRTUALSCREEN),
    }
}

fn mouse_event(flags: u32, (dx, dy): (i32, i32)) -> Input {
    let mouse = MouseInput { dx, dy, mouse_data: 0, flags, time: 0, extra: 0 };
    Input { kind: win32::INPUT_MOUSE, data: InputData { mouse } }
}

/// A key event by scan code. `extra_flags` is 0 for key down and `KEYEVENTF_KEYUP` for key up.
fn key_event(scan: u16, extra_flags: u32) -> Input {
    let keyboard = KeybdInput { vk: 0, scan, flags: win32::KEYEVENTF_SCANCODE | extra_flags, time: 0, extra: 0 };
    Input { kind: win32::INPUT_KEYBOARD, data: InputData { keyboard } }
}

fn send(events: &[Input]) -> Result<(), InputError> {
    let count = events.len() as u32;
    let sent = unsafe { win32::SendInput(count, events.as_ptr(), size_of::<Input>() as i32) };
    if sent == count { Ok(()) } else { Err(InputError::Refused(unsafe { win32::GetLastError() })) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_THROTTLE: Duration = Duration::ZERO;

    /// Records what it was asked to send and can be told to refuse.
    #[derive(Default)]
    struct FakeSink {
        sent: Vec<&'static str>,
        failing: bool,
    }

    impl FakeSink {
        fn record(&mut self, event: &'static str) -> Result<(), InputError> {
            if self.failing {
                return Err(InputError::Refused(5));
            }
            self.sent.push(event);
            Ok(())
        }
    }

    impl InputSink for FakeSink {
        fn mouse_left_down(&mut self) -> Result<(), InputError> {
            self.record("down")
        }

        fn mouse_left_up(&mut self) -> Result<(), InputError> {
            self.record("up")
        }

        fn tap_key(&mut self, _key: Key) -> Result<(), InputError> {
            self.record("key")
        }

        fn move_cursor(&mut self, _to: ScreenPoint) -> Result<(), InputError> {
            self.record("move")
        }
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn a_glide_travels_through_the_points_between_and_ends_on_the_target() {
        let (from, to) = (ScreenPoint { x: 100, y: 900 }, ScreenPoint { x: 1100, y: 300 });
        let points = glide_points(from, to);
        assert_eq!((points.len(), points[points.len() - 1]), (GLIDE_STEPS as usize, to));
        assert!(points.windows(2).all(|pair| pair[0].x < pair[1].x && pair[0].y > pair[1].y), "{points:?}");
        assert!(points[0].x > from.x && points[0].x < from.x + 100, "it starts softly");
        let again = glide_points(ScreenPoint { x: 1101, y: 300 }, to);
        assert_eq!((again.len(), again[again.len() - 1]), (GLIDE_STEPS as usize, to));
        assert!(again.contains(&ScreenPoint { x: to.x - STEP_OFF, y: to.y - STEP_OFF }), "it leaves the button first");
    }

    #[test]
    fn holding_twice_presses_once() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
        assert!(latch.is_holding());
    }

    #[test]
    fn release_sends_up_only_when_held() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.release(start, NO_THROTTLE, &mut sink).unwrap();
        assert!(sink.sent.is_empty());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.release(start, NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        assert!(!latch.is_holding());
    }

    #[test]
    fn the_throttle_spaces_out_changes() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        let throttle = ms(10);
        latch.hold(start, throttle, &mut sink).unwrap();
        latch.release(start + ms(5), throttle, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
        assert!(latch.is_holding());
        latch.release(start + ms(10), throttle, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        latch.hold(start + ms(12), throttle, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        latch.hold(start + ms(20), throttle, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up", "down"]);
    }

    #[test]
    fn a_press_gap_caps_presses_and_never_delays_a_let_go() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.set_press_gap(Some(ms(150)));
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.release(start + ms(20), NO_THROTTLE, &mut sink).unwrap();
        latch.hold(start + ms(149), NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        latch.hold(start + ms(150), NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up", "down"]);
        latch.set_press_gap(None);
        latch.release(start + ms(160), NO_THROTTLE, &mut sink).unwrap();
        latch.hold(start + ms(161), NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up", "down", "up", "down"]);
    }

    #[test]
    fn force_release_sends_up_even_when_believed_up() {
        let (mut latch, mut sink) = (MouseLatch::default(), FakeSink::default());
        latch.force_release(Instant::now(), &mut sink).unwrap();
        assert_eq!(sink.sent, ["up"]);
    }

    #[test]
    fn force_release_ignores_the_throttle() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.hold(start + ms(1), ms(1000), &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
        latch.force_release(start + ms(2), &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        assert!(!latch.is_holding());
    }

    #[test]
    fn a_forced_release_counts_as_a_change_for_the_throttle() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.force_release(start, &mut sink).unwrap();
        latch.hold(start + ms(5), ms(10), &mut sink).unwrap();
        assert_eq!(sink.sent, ["up"]);
        latch.hold(start + ms(10), ms(10), &mut sink).unwrap();
        assert_eq!(sink.sent, ["up", "down"]);
    }

    #[test]
    fn a_refused_press_leaves_the_latch_up() {
        let (mut latch, start) = (MouseLatch::default(), Instant::now());
        let mut sink = FakeSink { failing: true, ..FakeSink::default() };
        assert!(latch.hold(start, NO_THROTTLE, &mut sink).is_err());
        assert!(!latch.is_holding());
        sink.failing = false;
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
        assert!(latch.is_holding());
    }

    #[test]
    fn a_refused_release_leaves_the_latch_down() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        sink.failing = true;
        assert!(latch.release(start, NO_THROTTLE, &mut sink).is_err());
        assert!(latch.is_holding());
        sink.failing = false;
        latch.release(start, NO_THROTTLE, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
    }

    #[test]
    fn the_longest_hold_is_enforced_at_the_limit() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        let limit = ms(1000);
        latch.enforce_max_hold(start, limit, &mut sink).unwrap();
        assert!(sink.sent.is_empty());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.enforce_max_hold(start + ms(999), limit, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
        latch.enforce_max_hold(start + ms(1000), limit, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
        assert!(!latch.is_holding());
    }

    #[test]
    fn a_zero_limit_releases_at_once() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.hold(start, NO_THROTTLE, &mut sink).unwrap();
        latch.enforce_max_hold(start, Duration::ZERO, &mut sink).unwrap();
        assert_eq!(sink.sent, ["down", "up"]);
    }

    #[test]
    fn a_clock_that_runs_backwards_counts_as_no_time_passed() {
        let (mut latch, mut sink, start) = (MouseLatch::default(), FakeSink::default(), Instant::now());
        latch.hold(start + ms(50), NO_THROTTLE, &mut sink).unwrap();
        latch.release(start, ms(10), &mut sink).unwrap();
        latch.enforce_max_hold(start, ms(10), &mut sink).unwrap();
        assert_eq!(sink.sent, ["down"]);
    }

    #[test]
    fn a_sink_receives_keys_and_moves() {
        let mut sink = FakeSink::default();
        sink.tap_key(Key::Enter).unwrap();
        sink.move_cursor(ScreenPoint { x: 1, y: 2 }).unwrap();
        assert_eq!(sink.sent, ["key", "move"]);
    }

    #[test]
    fn the_scan_codes_are_the_physical_keys() {
        assert_eq!(Key::Enter.scan_code(), 0x1C);
        assert_eq!(Key::Backslash.scan_code(), 0x2B);
        assert_eq!(Key::Digit1.scan_code(), 0x02);
        assert_eq!(Key::T.scan_code(), 0x14);
    }

    #[test]
    fn the_digit_keys_have_consecutive_scan_codes() {
        for slot in 1..=9 {
            let key = Key::digit(slot).expect("a digit key");
            assert_eq!(usize::from(key.scan_code()), 0x01 + slot, "slot {slot}");
        }
        assert_eq!(Key::digit(2), Some(Key::Digit2));
        assert_eq!(Key::digit(9).map(Key::scan_code), Some(0x0A));
        assert_eq!(Key::digit(0), None);
        assert_eq!(Key::digit(10), None);
    }

    #[test]
    fn a_refusal_names_the_windows_error() {
        assert_eq!(InputError::Refused(5).to_string(), "Windows refused the input (error 5)");
    }

    #[test]
    fn a_key_tap_is_a_scan_code_event_with_no_virtual_key() {
        let down = key_event(Key::T.scan_code(), 0);
        let up = key_event(Key::T.scan_code(), win32::KEYEVENTF_KEYUP);
        assert_eq!(down.kind, win32::INPUT_KEYBOARD);
        let (down, up) = unsafe { (down.data.keyboard, up.data.keyboard) };
        assert_eq!((down.vk, down.scan, down.flags), (0, 0x14, win32::KEYEVENTF_SCANCODE));
        assert_eq!(up.flags, win32::KEYEVENTF_SCANCODE | win32::KEYEVENTF_KEYUP);
    }
}
