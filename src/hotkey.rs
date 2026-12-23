// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

//! Global function-key hotkeys. One thread owns the registrations and runs their message loop.

use crate::settings::FunctionKey;
use crate::win32::{self, Msg, Point};
use std::fmt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

/// Every action a hotkey can have. An action's place in this list gives its hotkey id.
const ACTIONS: [HotkeyAction; 2] = [HotkeyAction::ToggleMacro, HotkeyAction::ExportWatched];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    ToggleMacro,
    ExportWatched,
}

impl HotkeyAction {
    /// The id Windows reports in `WM_HOTKEY` for this action.
    fn id(self) -> i32 {
        match self {
            HotkeyAction::ToggleMacro => 1,
            HotkeyAction::ExportWatched => 2,
        }
    }

    fn from_id(id: usize) -> Option<Self> {
        ACTIONS.into_iter().find(|action| action.id() as usize == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Taken(FunctionKey),
    Refused(u32),
    Stopped,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Taken(key) => write!(f, "{} is used by another program", key.label()),
            HotkeyError::Refused(code) => write!(f, "Windows refused the hotkey (error {code})"),
            HotkeyError::Stopped => write!(f, "hotkeys are not running"),
        }
    }
}

/// Turns the `GetLastError` code of a failed registration into the error shown to the user.
pub(crate) fn registration_error(code: u32, key: FunctionKey) -> HotkeyError {
    if code == win32::ERROR_HOTKEY_ALREADY_REGISTERED { HotkeyError::Taken(key) } else { HotkeyError::Refused(code) }
}

/// A request to move one action to another key, with the channel the answer goes back on.
struct Rebind {
    action: HotkeyAction,
    key: FunctionKey,
    answer: Sender<Result<(), HotkeyError>>,
}

/// What the hotkey thread reports once it has tried every binding.
struct Ready {
    thread_id: u32,
    failures: Vec<HotkeyError>,
}

/// The running hotkey thread. Dropping it releases the keys and ends the thread.
pub struct HotkeyHandle {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    requests: Sender<Rebind>,
    failures: Vec<HotkeyError>,
}

impl HotkeyHandle {
    /// The bindings that could not be registered when the thread started.
    pub fn failures(&self) -> &[HotkeyError] {
        &self.failures
    }

    /// Moves `action` to `key` and waits for the result. A refused key leaves the old one working.
    pub fn rebind(&self, action: HotkeyAction, key: FunctionKey) -> Result<(), HotkeyError> {
        let (answer, result) = mpsc::channel();
        self.requests.send(Rebind { action, key, answer }).map_err(|_| HotkeyError::Stopped)?;
        if !post(self.thread_id, win32::WM_APP) {
            return Err(HotkeyError::Stopped);
        }
        result.recv().unwrap_or(Err(HotkeyError::Stopped))
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        if post(self.thread_id, win32::WM_QUIT) {
            let _ = thread.join();
        }
    }
}

/// Posts a message with no arguments to a thread's queue.
fn post(thread_id: u32, message: u32) -> bool {
    unsafe { win32::PostThreadMessageW(thread_id, message, 0, 0) != 0 }
}

/// Starts the hotkey thread. Returns once the thread has tried to register every binding.
/// `on_fire` runs on the hotkey thread.
pub fn spawn(bindings: Vec<(FunctionKey, HotkeyAction)>, on_fire: Box<dyn Fn(HotkeyAction) + Send>) -> HotkeyHandle {
    let (requests, inbox) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    let thread = thread::spawn(move || {
        create_message_queue();
        let mut keys = Registered::default();
        let failures = bindings.into_iter().filter_map(|(key, action)| keys.bind(action, key).err()).collect();
        let _ = ready.send(Ready { thread_id: unsafe { win32::GetCurrentThreadId() }, failures });
        run_loop(&mut keys, &inbox, on_fire.as_ref());
        keys.release_all();
    });
    match started.recv() {
        Ok(ready) => HotkeyHandle { thread_id: ready.thread_id, thread: Some(thread), requests, failures: ready.failures },
        Err(_) => HotkeyHandle { thread_id: 0, thread: None, requests, failures: vec![HotkeyError::Stopped] },
    }
}

/// Windows creates a thread's message queue on its first message call. Doing that before reporting ready
/// means a message posted right after `spawn` is not lost.
fn create_message_queue() {
    let mut message = empty_message();
    unsafe { win32::PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, win32::PM_NOREMOVE) };
}

fn empty_message() -> Msg {
    Msg { hwnd: std::ptr::null_mut(), message: 0, wparam: 0, lparam: 0, time: 0, pt: Point { x: 0, y: 0 } }
}

/// Handles messages until `WM_QUIT` arrives or the queue fails.
fn run_loop(keys: &mut Registered, inbox: &Receiver<Rebind>, on_fire: &dyn Fn(HotkeyAction)) {
    let mut message = empty_message();
    while unsafe { win32::GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        match message.message {
            win32::WM_HOTKEY => {
                if let Some(action) = HotkeyAction::from_id(message.wparam) {
                    on_fire(action);
                }
            }
            win32::WM_APP => answer_requests(keys, inbox),
            _ => {}
        }
    }
}

fn answer_requests(keys: &mut Registered, inbox: &Receiver<Rebind>) {
    for request in inbox.try_iter() {
        let _ = request.answer.send(keys.rebind(request.action, request.key));
    }
}

/// The keys this thread holds, one slot per action in `ACTIONS` order.
#[derive(Default)]
struct Registered {
    keys: [Option<FunctionKey>; ACTIONS.len()],
}

impl Registered {
    fn slot(&mut self, action: HotkeyAction) -> &mut Option<FunctionKey> {
        &mut self.keys[action.id() as usize - 1]
    }

    /// Registers `key` for `action`, which must hold no key.
    fn bind(&mut self, action: HotkeyAction, key: FunctionKey) -> Result<(), HotkeyError> {
        let registered = unsafe { win32::RegisterHotKey(std::ptr::null_mut(), action.id(), win32::MOD_NOREPEAT, key.vk()) };
        if registered == 0 {
            return Err(registration_error(unsafe { win32::GetLastError() }, key));
        }
        *self.slot(action) = Some(key);
        Ok(())
    }

    fn release(&mut self, action: HotkeyAction) {
        if self.slot(action).take().is_some() {
            unsafe { win32::UnregisterHotKey(std::ptr::null_mut(), action.id()) };
        }
    }

    /// Moves `action` to `key`. If Windows refuses, the old key is registered again.
    fn rebind(&mut self, action: HotkeyAction, key: FunctionKey) -> Result<(), HotkeyError> {
        let old = *self.slot(action);
        self.release(action);
        let result = self.bind(action, key);
        if let (Err(_), Some(old)) = (&result, old) {
            let _ = self.bind(action, old);
        }
        result
    }

    fn release_all(&mut self) {
        for action in ACTIONS {
            self.release(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The tests that register F12 for real take turns, so one never sees the other's key as taken.
    static REAL_KEY: Mutex<()> = Mutex::new(());

    fn real_key_turn() -> std::sync::MutexGuard<'static, ()> {
        REAL_KEY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn a_taken_key_is_named() {
        let error = registration_error(1409, FunctionKey::F8);
        assert_eq!(error, HotkeyError::Taken(FunctionKey::F8));
        assert_eq!(error.to_string(), "F8 is used by another program");
    }

    #[test]
    fn any_other_failure_carries_its_code() {
        let error = registration_error(5, FunctionKey::F8);
        assert_eq!(error, HotkeyError::Refused(5));
        assert_eq!(error.to_string(), "Windows refused the hotkey (error 5)");
    }

    #[test]
    fn a_stopped_thread_is_said_in_words() {
        assert_eq!(HotkeyError::Stopped.to_string(), "hotkeys are not running");
    }

    #[test]
    fn every_action_has_its_own_id() {
        for action in ACTIONS {
            assert_eq!(HotkeyAction::from_id(action.id() as usize), Some(action));
        }
        assert_ne!(HotkeyAction::ToggleMacro.id(), HotkeyAction::ExportWatched.id());
        assert_eq!(HotkeyAction::from_id(0), None);
    }

    #[test]
    fn a_handle_spawns_reports_and_drops() {
        let _turn = real_key_turn();
        let handle = spawn(vec![(FunctionKey::F12, HotkeyAction::ExportWatched)], Box::new(|_| {}));
        let _ = handle.failures();
        drop(handle);
    }

    #[test]
    fn a_rebind_is_answered_and_a_key_cannot_be_held_twice() {
        let _turn = real_key_turn();
        let handle = spawn(Vec::new(), Box::new(|_| {}));
        assert!(handle.failures().is_empty());
        if handle.rebind(HotkeyAction::ExportWatched, FunctionKey::F12).is_ok() {
            let clash = handle.rebind(HotkeyAction::ToggleMacro, FunctionKey::F12);
            assert_eq!(clash, Err(HotkeyError::Taken(FunctionKey::F12)));
            assert_eq!(handle.rebind(HotkeyAction::ExportWatched, FunctionKey::F12), Ok(()));
        }
    }
}
