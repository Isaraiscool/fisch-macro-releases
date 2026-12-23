// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! The Win32 functions and structs the macro uses for input, windows, hotkeys, time and the shell,
//! declared by hand. Layouts follow Microsoft's documentation for x64.

use std::ffi::c_void;

pub type Hwnd = *mut c_void;
pub type EnumProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

pub const INPUT_MOUSE: u32 = 0;
pub const INPUT_KEYBOARD: u32 = 1;

pub const MOUSEEVENTF_MOVE: u32 = 0x0001;
pub const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
pub const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
pub const MOUSEEVENTF_WHEEL: u32 = 0x0800;
pub const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
pub const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;

pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_SCANCODE: u32 = 0x0008;

pub const SM_XVIRTUALSCREEN: i32 = 76;
pub const SM_YVIRTUALSCREEN: i32 = 77;
pub const SM_CXVIRTUALSCREEN: i32 = 78;
pub const SM_CYVIRTUALSCREEN: i32 = 79;

pub const WM_QUIT: u32 = 0x0012;
pub const WM_HOTKEY: u32 = 0x0312;
pub const WM_APP: u32 = 0x8000;
pub const PM_NOREMOVE: u32 = 0x0000;
pub const MOD_NOREPEAT: u32 = 0x4000;
pub const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

/// `AttachConsole`: the console of the process that started this one.
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
const PER_MONITOR_AWARE_V2: isize = -4;
/// The timer period asked for while the macro runs, in milliseconds.
const FINE_PERIOD_MS: u32 = 1;
/// `TIMERR_NOERROR`.
const TIMER_OK: u32 = 0;

/// `MOUSEINPUT`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MouseInput {
    pub dx: i32,
    pub dy: i32,
    pub mouse_data: u32,
    pub flags: u32,
    pub time: u32,
    pub extra: usize,
}

/// `KEYBDINPUT`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeybdInput {
    pub vk: u16,
    pub scan: u16,
    pub flags: u32,
    pub time: u32,
    pub extra: usize,
}

/// The union inside `INPUT`.
#[repr(C)]
pub union InputData {
    pub mouse: MouseInput,
    pub keyboard: KeybdInput,
}

/// `INPUT`.
#[repr(C)]
pub struct Input {
    pub kind: u32,
    pub data: InputData,
}

/// `RECT`.
#[repr(C)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `POINT`.
#[repr(C)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// `MSG`.
#[repr(C)]
pub struct Msg {
    pub hwnd: Hwnd,
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub time: u32,
    pub pt: Point,
}

/// `SYSTEMTIME`.
#[repr(C)]
#[derive(Default)]
pub struct WinSystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    pub fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    pub fn GetSystemMetrics(index: i32) -> i32;
    pub fn EnumWindows(callback: EnumProc, param: isize) -> i32;
    pub fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
    pub fn IsWindowVisible(hwnd: Hwnd) -> i32;
    pub fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    pub fn ClientToScreen(hwnd: Hwnd, point: *mut Point) -> i32;
    pub fn GetForegroundWindow() -> Hwnd;
    pub fn GetCursorPos(point: *mut Point) -> i32;
    pub fn WindowFromPoint(point: Point) -> Hwnd;
    pub fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    pub fn GetThreadDpiAwarenessContext() -> isize;
    pub fn AreDpiAwarenessContextsEqual(a: isize, b: isize) -> i32;
    pub fn RegisterHotKey(hwnd: Hwnd, id: i32, modifiers: u32, vk: u32) -> i32;
    pub fn UnregisterHotKey(hwnd: Hwnd, id: i32) -> i32;
    pub fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, filter_min: u32, filter_max: u32) -> i32;
    pub fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    pub fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, filter_min: u32, filter_max: u32, remove: u32) -> i32;
    pub fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    pub fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    pub fn SetLayeredWindowAttributes(hwnd: Hwnd, key: u32, alpha: u8, flags: u32) -> i32;
    pub fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    pub fn BringWindowToTop(hwnd: Hwnd) -> i32;
    pub fn AttachThreadInput(attach: u32, attach_to: u32, on: i32) -> i32;
    pub fn IsIconic(hwnd: Hwnd) -> i32;
    pub fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    pub fn GetWindow(hwnd: Hwnd, command: u32) -> Hwnd;
    pub fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
}

/// GetWindow: the window below this one in the Z-order.
pub const GW_HWNDNEXT: u32 = 2;
/// A tool window: a floating palette, never one a player switches to.
pub const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
/// DwmGetWindowAttribute: whether the window is cloaked (shown as visible but not drawn, such as a suspended store app).
pub const DWMWA_CLOAKED: u32 = 14;

#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmGetWindowAttribute(hwnd: Hwnd, attribute: u32, value: *mut c_void, size: u32) -> i32;
}

/// ShowWindow: restores a minimised window to its size and place.
pub const SW_RESTORE: i32 = 9;

pub const GWL_EXSTYLE: i32 = -20;
pub const WS_EX_LAYERED: isize = 0x0008_0000;
pub const WS_EX_TOPMOST: isize = 0x0000_0008;
pub const WS_EX_TRANSPARENT: isize = 0x0000_0020;
pub const WS_EX_NOACTIVATE: isize = 0x0800_0000;
pub const LWA_ALPHA: u32 = 0x2;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetLastError() -> u32;
    pub fn GetLocalTime(system_time: *mut WinSystemTime);
    pub fn GetCurrentThreadId() -> u32;
    pub fn AttachConsole(process_id: u32) -> i32;
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period_ms: u32) -> u32;
    fn timeEndPeriod(period_ms: u32) -> u32;
}

/// A 1 ms system timer period for as long as this value lives.
/// Without it a wait of a few milliseconds is rounded up to about 15.6 ms and 120 ticks per second cannot be held.
pub struct FineTimer(());

impl FineTimer {
    /// `None` when Windows refuses the period.
    pub fn begin() -> Option<Self> {
        let answer = unsafe { timeBeginPeriod(FINE_PERIOD_MS) };
        (answer == TIMER_OK).then_some(FineTimer(()))
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        unsafe { timeEndPeriod(FINE_PERIOD_MS) };
    }
}

/// `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (Windows 10 1803 and later).
const HIGH_RESOLUTION_TIMER: u32 = 0x0000_0002;
/// `TIMER_ALL_ACCESS`.
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
const INFINITE: u32 = u32::MAX;
const WAIT_OBJECT_0: u32 = 0;
const THREAD_PRIORITY_NORMAL: i32 = 0;
const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
/// `ProcessPowerThrottling` in `PROCESS_INFORMATION_CLASS`.
const PROCESS_POWER_THROTTLING: i32 = 4;
const POWER_THROTTLING_VERSION: u32 = 1;
const POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
const POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

/// `PROCESS_POWER_THROTTLING_STATE`.
#[repr(C)]
struct PowerThrottling {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateWaitableTimerExW(attributes: *const c_void, name: *const u16, flags: u32, access: u32) -> *mut c_void;
    fn SetWaitableTimer(timer: *mut c_void, due: *const i64, period: i32, routine: *const c_void, argument: *const c_void, resume: i32) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetCurrentThread() -> *mut c_void;
    fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn SetProcessInformation(process: *mut c_void, class: i32, information: *const c_void, size: u32) -> i32;
}

/// A high-resolution waitable timer: a sleep on it wakes within a fraction of a millisecond, whatever the
/// system timer period is, also while the app's window is hidden behind Roblox.
pub struct PreciseTimer(*mut c_void);

impl PreciseTimer {
    /// `None` on a Windows too old for high-resolution timers.
    pub fn new() -> Option<Self> {
        let handle = unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), HIGH_RESOLUTION_TIMER, TIMER_ALL_ACCESS) };
        (!handle.is_null()).then_some(PreciseTimer(handle))
    }

    /// Sleeps for `time`. False when the timer could not be used, and then it did not sleep.
    pub fn sleep(&self, time: std::time::Duration) -> bool {
        // A negative due time is relative, in 100 ns units.
        let units = i64::try_from(time.as_nanos() / 100).unwrap_or(i64::MAX).max(1);
        let due = -units;
        unsafe {
            SetWaitableTimer(self.0, &due, 0, std::ptr::null(), std::ptr::null(), 0) != 0 && WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0
        }
    }
}

impl Drop for PreciseTimer {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The calling thread runs above normal priority for as long as this value lives, so a busy Roblox does not
/// hold a tick back. Made and dropped on the same thread.
pub struct ThreadBoost(());

impl ThreadBoost {
    pub fn begin() -> Option<Self> {
        let raised = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) != 0 };
        raised.then_some(ThreadBoost(()))
    }
}

impl Drop for ThreadBoost {
    fn drop(&mut self) {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) };
    }
}

/// Asks Windows not to slow this process down when its window is hidden: no efficiency mode, and the 1 ms timer
/// period is kept. Without it Windows 11 may ignore the timer period of a process whose window is covered.
pub fn keep_full_speed() -> bool {
    let mask = POWER_THROTTLING_EXECUTION_SPEED | POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    let state = PowerThrottling { version: POWER_THROTTLING_VERSION, control_mask: mask, state_mask: 0 };
    let size = std::mem::size_of::<PowerThrottling>() as u32;
    unsafe { SetProcessInformation(GetCurrentProcess(), PROCESS_POWER_THROTTLING, (&raw const state).cast(), size) != 0 }
}

/// Joins the console of the terminal that started this program, so a windowed build can print to it.
pub fn attach_parent_console() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

/// Makes client rectangles come back in physical pixels on every monitor.
pub fn enable_per_monitor_dpi() -> bool {
    unsafe { SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2) != 0 }
}

/// Whether this thread sees real screen pixels on every monitor, from the exe manifest or the call above.
/// Without it Windows scales the window and cursor numbers on a scaled display and clicks land off.
pub fn is_per_monitor_dpi() -> bool {
    unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), PER_MONITOR_AWARE_V2) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn the_structs_have_the_sizes_windows_expects() {
        assert_eq!(size_of::<MouseInput>(), 32);
        assert_eq!(size_of::<KeybdInput>(), 24);
        assert_eq!(size_of::<Input>(), 40);
        assert_eq!(size_of::<Rect>(), 16);
        assert_eq!(size_of::<Point>(), 8);
        assert_eq!(size_of::<Msg>(), 48);
        assert_eq!(size_of::<WinSystemTime>(), 16);
        assert_eq!(size_of::<PowerThrottling>(), 12);
    }

    #[test]
    fn the_precise_timer_sleeps_about_as_long_as_asked() {
        let Some(timer) = PreciseTimer::new() else { return };
        let started = std::time::Instant::now();
        assert!(timer.sleep(std::time::Duration::from_millis(2)));
        let slept = started.elapsed();
        assert!(slept >= std::time::Duration::from_micros(1900), "{slept:?}");
    }
}
