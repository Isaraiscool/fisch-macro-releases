// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::cell::Cell;

use crate::coords::{ClientRect, ScreenPoint};
use crate::win32::{self, Hwnd, Point, Rect};

pub trait GameWindow {
    /// The client area in physical screen pixels, or None when minimised or gone.
    fn client_rect(&self) -> Option<ClientRect>;
    /// True while the foreground window belongs to the game process.
    fn is_foreground(&self) -> bool;
    fn cursor(&self) -> Option<ScreenPoint>;
    /// True when a click at `point` would reach the game, not a window on top of it (such as this app's own,
    /// which would take the focus).
    fn shows_game_at(&self, _point: ScreenPoint) -> bool {
        true
    }
    /// Brings the game's window to the front, as a Start pressed in this app's window must (the press made this
    /// app the front window). It never clicks into the game. True when the game is in front afterwards.
    fn bring_to_front(&self) -> bool {
        self.is_foreground()
    }
    /// True when the game's window is the first real window right behind the front one (this app's own, just
    /// after a press in it). Only then does a Start pressed in this app bring the game to the front.
    fn is_right_behind_front(&self) -> bool {
        false
    }
}

/// The main visible window of one Roblox process.
pub struct RobloxWindow {
    pid: u32,
    hwnd: Cell<Hwnd>,
}

impl RobloxWindow {
    pub fn for_pid(pid: u32) -> Self {
        Self { pid, hwnd: Cell::new(std::ptr::null_mut()) }
    }

    /// Whether the game's window is in front within 300 ms: Windows switches windows a moment after it is asked.
    fn came_to_front(&self) -> bool {
        for _ in 0..30 {
            if self.is_foreground() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.is_foreground()
    }

    /// The remembered window, searched for again only when it no longer belongs to the process.
    fn window(&self) -> Option<Hwnd> {
        let known = self.hwnd.get();
        if !known.is_null() && owner_pid(known) == self.pid {
            return Some(known);
        }
        let found = find_window(self.pid)?;
        self.hwnd.set(found);
        Some(found)
    }
}

impl GameWindow for RobloxWindow {
    fn client_rect(&self) -> Option<ClientRect> {
        let hwnd = self.window()?;
        let mut size = Rect { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { win32::GetClientRect(hwnd, &mut size) } == 0 {
            return None;
        }
        let mut origin = Point { x: 0, y: 0 };
        if unsafe { win32::ClientToScreen(hwnd, &mut origin) } == 0 {
            return None;
        }
        let client = ClientRect {
            x: origin.x,
            y: origin.y,
            w: size.right - size.left,
            h: size.bottom - size.top,
        };
        (client.w > 0 && client.h > 0).then_some(client)
    }

    fn is_foreground(&self) -> bool {
        let foreground = unsafe { win32::GetForegroundWindow() };
        !foreground.is_null() && owner_pid(foreground) == self.pid
    }

    fn cursor(&self) -> Option<ScreenPoint> {
        let mut point = Point { x: 0, y: 0 };
        if unsafe { win32::GetCursorPos(&mut point) } == 0 {
            return None;
        }
        Some(ScreenPoint { x: point.x, y: point.y })
    }

    fn bring_to_front(&self) -> bool {
        let Some(hwnd) = self.window() else { return false };
        // Windows lets this process move the focus because its window is the one in front right now.
        unsafe {
            if win32::IsIconic(hwnd) != 0 {
                win32::ShowWindow(hwnd, win32::SW_RESTORE);
            }
            win32::SetForegroundWindow(hwnd);
        }
        if self.came_to_front() {
            return true;
        }
        // This call runs on the worker thread, not the thread of the window in front: sharing that thread's input
        // state for the moment of the switch is what Windows asks for.
        unsafe {
            let front = win32::GetForegroundWindow();
            let front_thread = if front.is_null() { 0 } else { win32::GetWindowThreadProcessId(front, std::ptr::null_mut()) };
            let me = win32::GetCurrentThreadId();
            let attached = front_thread != 0 && front_thread != me && win32::AttachThreadInput(me, front_thread, 1) != 0;
            win32::BringWindowToTop(hwnd);
            win32::SetForegroundWindow(hwnd);
            if attached {
                win32::AttachThreadInput(me, front_thread, 0);
            }
        }
        let fronted = self.came_to_front();
        log::debug!("Start: the second way of bringing Roblox to the front {}", if fronted { "worked" } else { "failed too" });
        fronted
    }

    fn is_right_behind_front(&self) -> bool {
        let Some(game) = self.window() else { return false };
        let front = unsafe { win32::GetForegroundWindow() };
        if front.is_null() || owner_pid(front) != std::process::id() {
            return false;
        }
        let mut next = front;
        // The Z-order is finite; the cap only guards against a list that changes under the walk.
        for _ in 0..512 {
            next = unsafe { win32::GetWindow(next, win32::GW_HWNDNEXT) };
            if next.is_null() {
                return false;
            }
            if next == game {
                return true;
            }
            if is_real_window(next) && !is_overlay(next) && owner_pid(next) != std::process::id() {
                log::info!("Start: the window right behind this one belongs to process {}, not Roblox", owner_pid(next));
                return false;
            }
        }
        false
    }

    fn shows_game_at(&self, point: ScreenPoint) -> bool {
        let top = unsafe { win32::WindowFromPoint(Point { x: point.x, y: point.y }) };
        !top.is_null() && owner_pid(top) == self.pid
    }
}

/// This app's own window, found once and remembered.
pub struct OwnWindow(Cell<Hwnd>);

impl Default for OwnWindow {
    fn default() -> Self {
        Self(Cell::new(std::ptr::null_mut()))
    }
}

impl OwnWindow {
    fn hwnd(&self) -> Option<Hwnd> {
        let pid = std::process::id();
        let known = self.0.get();
        if !known.is_null() && owner_pid(known) == pid {
            return Some(known);
        }
        let found = find_window(pid)?;
        self.0.set(found);
        Some(found)
    }

    /// Sets how solid the window is, 255 being fully solid. Returns false when the window was not found.
    pub fn set_opacity(&self, alpha: u8) -> bool {
        let Some(hwnd) = self.hwnd() else { return false };
        unsafe {
            let style = win32::GetWindowLongPtrW(hwnd, win32::GWL_EXSTYLE);
            if style & win32::WS_EX_LAYERED == 0 {
                win32::SetWindowLongPtrW(hwnd, win32::GWL_EXSTYLE, style | win32::WS_EX_LAYERED);
            }
            win32::SetLayeredWindowAttributes(hwnd, 0, alpha, win32::LWA_ALPHA) != 0
        }
    }
}

/// A window a player would see as one: visible, not minimised, drawn, not a tool window and not empty.
fn is_real_window(hwnd: Hwnd) -> bool {
    unsafe {
        if win32::IsWindowVisible(hwnd) == 0 || win32::IsIconic(hwnd) != 0 {
            return false;
        }
        if win32::GetWindowLongPtrW(hwnd, win32::GWL_EXSTYLE) & win32::WS_EX_TOOLWINDOW != 0 {
            return false;
        }
        let mut cloaked: u32 = 0;
        let size = std::mem::size_of::<u32>() as u32;
        if win32::DwmGetWindowAttribute(hwnd, win32::DWMWA_CLOAKED, (&raw mut cloaked).cast(), size) == 0 && cloaked != 0 {
            return false;
        }
        let mut rect = Rect { left: 0, top: 0, right: 0, bottom: 0 };
        win32::GetWindowRect(hwnd, &mut rect) != 0 && rect.right > rect.left && rect.bottom > rect.top
    }
}

/// A window that sits over others without taking the focus or the clicks: an always-on-top overlay (a game bar,
/// an FPS counter, a pinned clock), a click-through layer or one that never activates. A user clicking this app
/// from Roblox never meant one of these, so they do not count as the window behind it. Roblox itself is never
/// one of these.
fn is_overlay(hwnd: Hwnd) -> bool {
    let style = unsafe { win32::GetWindowLongPtrW(hwnd, win32::GWL_EXSTYLE) };
    style & (win32::WS_EX_TOPMOST | win32::WS_EX_TRANSPARENT | win32::WS_EX_NOACTIVATE) != 0
}

fn owner_pid(hwnd: Hwnd) -> u32 {
    let mut pid = 0;
    unsafe { win32::GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

struct Search {
    pid: u32,
    found: Option<Hwnd>,
}

fn find_window(pid: u32) -> Option<Hwnd> {
    let mut search = Search { pid, found: None };
    unsafe { win32::EnumWindows(visit, &mut search as *mut Search as isize) };
    search.found
}

unsafe extern "system" fn visit(hwnd: Hwnd, param: isize) -> i32 {
    let search = unsafe { &mut *(param as *mut Search) };
    if unsafe { win32::IsWindowVisible(hwnd) } != 0 && owner_pid(hwnd) == search.pid {
        search.found = Some(hwnd);
        return 0;
    }
    1
}
