// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The mouse wheel for the feeding run. `input.rs` has no wheel, so the aquarium sends its own notches.

use std::mem::size_of;

use crate::input::InputError;
use crate::win32::{self, Input, InputData, MOUSEEVENTF_WHEEL, MouseInput};

/// One notch of the wheel, in the units `SendInput` takes. Positive wheel data scrolls up, negative down.
const WHEEL_DELTA: i32 = 120;

pub trait WheelSink {
    /// Scrolls the wheel one notch up.
    fn scroll_notch_up(&mut self) -> Result<(), InputError>;
    /// Scrolls the wheel one notch down.
    fn scroll_notch_down(&mut self) -> Result<(), InputError>;
}

/// The real wheel: one normal `SendInput` wheel event per notch.
pub struct SendWheel;

impl WheelSink for SendWheel {
    fn scroll_notch_up(&mut self) -> Result<(), InputError> {
        send_wheel(WHEEL_DELTA)
    }

    fn scroll_notch_down(&mut self) -> Result<(), InputError> {
        send_wheel(-WHEEL_DELTA)
    }
}

/// One normal `SendInput` wheel event of `delta` units. The wheel data is a signed number in an unsigned field.
fn send_wheel(delta: i32) -> Result<(), InputError> {
    let data = MouseInput { dx: 0, dy: 0, mouse_data: delta as u32, flags: MOUSEEVENTF_WHEEL, time: 0, extra: 0 };
    let input = Input { kind: win32::INPUT_MOUSE, data: InputData { mouse: data } };
    let sent = unsafe { win32::SendInput(1, &input, size_of::<Input>() as i32) };
    if sent == 1 { Ok(()) } else { Err(InputError::Refused(unsafe { win32::GetLastError() })) }
}

#[cfg(any(test, feature = "dev-tools"))]
/// Logs the notch and sends nothing. Used by the dry run.
pub struct DryWheel;

#[cfg(any(test, feature = "dev-tools"))]
impl WheelSink for DryWheel {
    fn scroll_notch_up(&mut self) -> Result<(), InputError> {
        log::info!("dry run: would scroll one notch up");
        Ok(())
    }

    fn scroll_notch_down(&mut self) -> Result<(), InputError> {
        log::info!("dry run: would scroll one notch down");
        Ok(())
    }
}
