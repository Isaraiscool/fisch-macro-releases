// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

use std::cell::Cell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

pub const ROBLOX_EXE: &str = "RobloxPlayerBeta.exe";
/// The Microsoft Store Roblox. Other Store apps share the name, so its path must name Roblox too.
pub const STORE_EXE: &str = "Windows10Universal.exe";
/// In the path of the Microsoft Store Roblox: `...\WindowsApps\ROBLOXCORPORATION.ROBLOX_...`.
const STORE_PACKAGE: &str = "robloxcorporation.roblox";

type RawHandle = *mut c_void;

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const PROCESS_VM_READ: u32 = 0x0010;
const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const LIST_MODULES_ALL: u32 = 0x03;
/// Length of the executable name in a process entry, in UTF-16 units (MAX_PATH).
const EXE_NAME_UNITS: usize = 260;
/// Room for the image path, in UTF-16 units.
const PATH_UNITS: usize = 1024;
/// Lowest and highest address a 64-bit Windows program can own.
const USER_SPACE_FIRST: usize = 0x1_0000;
const USER_SPACE_LAST: usize = 0x0000_7FFF_FFFF_FFFF;

thread_local! {
    /// Reads of game memory made on this thread, and the nanoseconds they took, since the thread started.
    static READ_TALLY: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// How many game memory reads this thread has made and how long they took in all, since it started.
/// The worker takes the difference over a tick to see what its reads cost.
pub fn read_tally() -> (u64, Duration) {
    let (count, nanos) = READ_TALLY.with(Cell::get);
    (count, Duration::from_nanos(nanos))
}

fn tally_read(started: Instant) {
    let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    READ_TALLY.with(|tally| {
        let (count, total) = tally.get();
        tally.set((count + 1, total.saturating_add(nanos)));
    });
}

/// PROCESSENTRY32W, one row of a process snapshot.
#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    default_heap: usize,
    module: u32,
    threads: u32,
    parent_pid: u32,
    priority: i32,
    flags: u32,
    exe_file: [u16; EXE_NAME_UNITS],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> RawHandle;
    fn Process32FirstW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
    fn CloseHandle(handle: RawHandle) -> i32;
    fn GetLastError() -> u32;
    fn ReadProcessMemory(process: RawHandle, address: *const c_void, out: *mut c_void, size: usize, read: *mut usize) -> i32;
    fn K32EnumProcessModulesEx(process: RawHandle, modules: *mut RawHandle, bytes: u32, needed: *mut u32, filter: u32) -> i32;
    fn QueryFullProcessImageNameW(process: RawHandle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
}

/// A kernel handle that is closed when dropped.
struct Handle(RawHandle);

impl Handle {
    /// None for the two values Windows uses for "no handle": null and INVALID_HANDLE_VALUE.
    fn checked(raw: RawHandle) -> Option<Self> {
        (!raw.is_null() && raw as isize != -1).then_some(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// The pid of the first running process whose executable is `exe_name`, ignoring ASCII case.
pub fn find_pid(exe_name: &str) -> Option<u32> {
    first_process(|entry| exe_name_of(entry).eq_ignore_ascii_case(exe_name))
}

/// The running Roblox: the pid and its executable name. The Roblox launcher's (and Bloxstrap's) player first,
/// then the Microsoft Store one.
pub fn find_roblox() -> Option<(u32, &'static str)> {
    if let Some(pid) = find_pid(ROBLOX_EXE) {
        return Some((pid, ROBLOX_EXE));
    }
    let store = |entry: &ProcessEntry| exe_name_of(entry).eq_ignore_ascii_case(STORE_EXE) && image_path_of(entry.pid).is_some_and(|path| is_store_roblox(&path));
    first_process(store).map(|pid| (pid, STORE_EXE))
}

/// True for the path of the Microsoft Store Roblox.
pub fn is_store_roblox(path: &str) -> bool {
    path.to_ascii_lowercase().contains(STORE_PACKAGE)
}

/// The image path of `pid`, read with the least access that allows it.
fn image_path_of(pid: u32) -> Option<String> {
    let handle = Handle::checked(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    let mut path = [0u16; PATH_UNITS];
    let mut length = PATH_UNITS as u32;
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&path[..(length as usize).min(PATH_UNITS)]))
}

/// Whether the process `pid` is still running as `exe_name`. Other processes of that name do not count.
pub fn is_running(exe_name: &str, pid: u32) -> bool {
    first_process(|entry| entry.pid == pid && exe_name_of(entry).eq_ignore_ascii_case(exe_name)).is_some()
}

/// The pid of the first row of a fresh process snapshot that `wanted` accepts.
fn first_process(wanted: impl Fn(&ProcessEntry) -> bool) -> Option<u32> {
    let snapshot = Handle::checked(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
    entry.size = size_of::<ProcessEntry>() as u32;
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while more {
        if wanted(&entry) {
            return Some(entry.pid);
        }
        more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }
    None
}

fn exe_name_of(entry: &ProcessEntry) -> String {
    let length = entry.exe_file.iter().position(|&unit| unit == 0).unwrap_or(EXE_NAME_UNITS);
    String::from_utf16_lossy(&entry.exe_file[..length])
}

/// Where the bytes of a `Process` come from.
enum Memory {
    Live(Handle),
    /// Bytes a test wrote, standing in for the game's memory from address `start` on.
    #[cfg(test)]
    Fake { start: usize, bytes: std::rc::Rc<std::cell::RefCell<Vec<u8>>> },
}

impl Memory {
    /// The kernel handle. None for fake memory.
    fn handle(&self) -> Option<&Handle> {
        match self {
            Memory::Live(handle) => Some(handle),
            #[cfg(test)]
            Memory::Fake { .. } => None,
        }
    }
}

/// Roblox opened for reading. Holds a raw handle, so every thread attaches for itself.
pub struct Process {
    pub pid: u32,
    pub base: usize,
    memory: Memory,
    /// How many reads were asked for. Tests measure the cost of a tick with it.
    #[cfg(test)]
    reads: std::cell::Cell<u64>,
}

impl Process {
    pub fn attach(pid: u32) -> Result<Self, String> {
        let handle = open_for_reading(pid).ok_or_else(|| format!("Can't open Roblox (pid {pid}, error {}).", last_error()))?;
        let base = main_module(&handle).ok_or_else(|| format!("Can't list Roblox modules (error {}).", last_error()))?;
        Ok(Self {
            pid,
            base,
            memory: Memory::Live(handle),
            #[cfg(test)]
            reads: std::cell::Cell::new(0),
        })
    }

    /// A process whose memory is `bytes`, starting at address `start`. The test keeps `bytes` to change them later.
    #[cfg(test)]
    pub fn fake(start: usize, bytes: std::rc::Rc<std::cell::RefCell<Vec<u8>>>) -> Self {
        Self { pid: FAKE_PID, base: start, memory: Memory::Fake { start, bytes }, reads: std::cell::Cell::new(0) }
    }

    #[cfg(test)]
    pub fn read_count(&self) -> u64 {
        self.reads.get()
    }

    pub fn image_path(&self) -> Result<String, String> {
        let mut path = [0u16; PATH_UNITS];
        let mut length = PATH_UNITS as u32;
        let handle = self.memory.handle().ok_or("A fake process has no path.")?;
        if unsafe { QueryFullProcessImageNameW(handle.0, 0, path.as_mut_ptr(), &mut length) } == 0 {
            return Err(format!("Can't read the Roblox path (error {}).", last_error()));
        }
        Ok(String::from_utf16_lossy(&path[..(length as usize).min(PATH_UNITS)]))
    }

    /// True only when all of `out` was filled from the game's memory.
    pub fn read_bytes(&self, address: usize, out: &mut [u8]) -> bool {
        if address == 0 || out.is_empty() {
            return false;
        }
        #[cfg(test)]
        self.reads.set(self.reads.get() + 1);
        match &self.memory {
            Memory::Live(handle) => {
                let started = Instant::now();
                let mut read = 0usize;
                let done = unsafe { ReadProcessMemory(handle.0, address as *const c_void, out.as_mut_ptr().cast(), out.len(), &mut read) };
                tally_read(started);
                done != 0 && read == out.len()
            }
            #[cfg(test)]
            Memory::Fake { start, bytes } => {
                tally_read(Instant::now());
                read_fake(&bytes.borrow(), *start, address, out)
            }
        }
    }

    fn read_array<const N: usize>(&self, address: usize) -> Option<[u8; N]> {
        let mut bytes = [0u8; N];
        self.read_bytes(address, &mut bytes).then_some(bytes)
    }

    /// The pointer stored at `address`, or 0 when it cannot be read. 0 is never a valid pointer here.
    pub fn read_ptr(&self, address: usize) -> usize {
        self.read_array(address).map_or(0, usize::from_le_bytes)
    }

    pub fn read_i32(&self, address: usize) -> Option<i32> {
        self.read_array(address).map(i32::from_le_bytes)
    }

    pub fn read_i64(&self, address: usize) -> Option<i64> {
        self.read_array(address).map(i64::from_le_bytes)
    }

    pub fn read_f32(&self, address: usize) -> Option<f32> {
        self.read_array(address).map(f32::from_le_bytes)
    }

    pub fn read_u8(&self, address: usize) -> Option<u8> {
        self.read_array::<1>(address).map(|bytes| bytes[0])
    }
}

/// A pid no real process has. Fake processes carry it.
#[cfg(test)]
pub const FAKE_PID: u32 = u32::MAX;

/// Copies `out.len()` fake bytes from `address`. False when any of them lies outside `bytes`.
#[cfg(test)]
fn read_fake(bytes: &[u8], start: usize, address: usize, out: &mut [u8]) -> bool {
    let Some(from) = address.checked_sub(start) else {
        return false;
    };
    match from.checked_add(out.len()).and_then(|to| bytes.get(from..to)) {
        Some(found) => {
            out.copy_from_slice(found);
            true
        }
        None => false,
    }
}

/// Query and read rights only. The limited query right is the one fallback.
fn open_for_reading(pid: u32) -> Option<Handle> {
    [PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION]
        .into_iter()
        .find_map(|query| Handle::checked(unsafe { OpenProcess(query | PROCESS_VM_READ, 0, pid) }))
}

/// The load address of the main module: the first module Windows lists.
fn main_module(handle: &Handle) -> Option<usize> {
    let mut module: RawHandle = std::ptr::null_mut();
    let mut needed = 0u32;
    let bytes = size_of::<RawHandle>() as u32;
    let listed = unsafe { K32EnumProcessModulesEx(handle.0, &mut module, bytes, &mut needed, LIST_MODULES_ALL) };
    (listed != 0 && !module.is_null()).then_some(module as usize)
}

/// The Roblox build name in an install path: the folder named `version-` plus hex digits.
pub fn version_hash(image_path: &str) -> Option<String> {
    image_path.split(['\\', '/']).find(|part| is_build_name(part)).map(str::to_string)
}

pub fn is_build_name(part: &str) -> bool {
    part.strip_prefix("version-").is_some_and(|hex| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn is_user_pointer(value: usize) -> bool {
    (USER_SPACE_FIRST..=USER_SPACE_LAST).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_hash_is_the_version_folder() {
        let path = r"C:\Users\someone\AppData\Local\Roblox\Versions\version-dd5930ab197f4590\RobloxPlayerBeta.exe";
        assert_eq!(version_hash(path).as_deref(), Some("version-dd5930ab197f4590"));
        assert_eq!(version_hash("C:/Roblox/Versions/version-0A1b/RobloxPlayerBeta.exe").as_deref(), Some("version-0A1b"));
    }

    #[test]
    fn version_hash_is_none_without_a_version_folder() {
        assert_eq!(version_hash(r"C:\Program Files\WindowsApps\ROBLOXCORPORATION.ROBLOX\RobloxPlayerBeta.exe"), None);
        assert_eq!(version_hash(r"C:\Roblox\version-\RobloxPlayerBeta.exe"), None);
        assert_eq!(version_hash(r"C:\Roblox\version-latest\RobloxPlayerBeta.exe"), None);
    }

    #[test]
    fn process_entry_has_the_windows_size() {
        assert_eq!(size_of::<ProcessEntry>(), 568);
    }

    #[test]
    fn user_pointers_are_inside_user_space() {
        assert!(!is_user_pointer(0xFFFF));
        assert!(is_user_pointer(0x1_0000_0000));
        assert!(!is_user_pointer(0xFFFF_8000_0000_0000));
        assert!(is_user_pointer(0x1_0000));
        assert!(is_user_pointer(0x0000_7FFF_FFFF_FFFF));
        assert!(!is_user_pointer(0));
    }

    #[test]
    fn a_process_counts_as_running_only_under_its_own_pid_and_name() {
        let exe = std::env::current_exe().expect("the test program's path");
        let name = exe.file_name().and_then(|name| name.to_str()).expect("its file name");
        let pid = std::process::id();
        assert!(is_running(name, pid));
        assert!(is_running(&name.to_uppercase(), pid));
        assert!(!is_running("no-such-program.exe", pid));
        assert!(!is_running(name, FAKE_PID));
    }

    #[test]
    fn a_fake_process_reads_its_bytes_and_counts_the_reads() {
        let bytes = std::rc::Rc::new(std::cell::RefCell::new(vec![7u8, 0, 0, 0, 9]));
        let process = Process::fake(0x1000, std::rc::Rc::clone(&bytes));
        assert_eq!(process.read_i32(0x1000), Some(7));
        assert_eq!(process.read_u8(0x1004), Some(9));
        assert_eq!(process.read_u8(0x1005), None);
        assert_eq!(process.read_u8(0xFFF), None);
        assert_eq!(process.read_i32(0x1002), None);
        bytes.borrow_mut()[4] = 3;
        assert_eq!(process.read_u8(0x1004), Some(3));
        assert_eq!(process.read_count(), 6);
    }

    #[test]
    fn the_thread_tally_counts_every_read() {
        let bytes = std::rc::Rc::new(std::cell::RefCell::new(vec![1u8; 8]));
        let process = Process::fake(0x1000, bytes);
        let (before, _) = read_tally();
        assert_eq!(process.read_u8(0x1000), Some(1));
        assert_eq!(process.read_u8(0x2000), None);
        assert!(!process.read_bytes(0, &mut [0u8; 4]), "a null address is not read");
        assert_eq!(read_tally().0 - before, 2);
    }

    #[test]
    fn exe_name_stops_at_the_terminator() {
        let mut entry: ProcessEntry = unsafe { std::mem::zeroed() };
        for (slot, unit) in entry.exe_file.iter_mut().zip("Roblox.exe".encode_utf16()) {
            *slot = unit;
        }
        assert_eq!(exe_name_of(&entry), "Roblox.exe");
    }

    #[test]
    fn only_the_store_roblox_path_counts_as_roblox() {
        assert!(is_store_roblox(r"C:\Program Files\WindowsApps\ROBLOXCORPORATION.ROBLOX_2.700.0.0_x64__55nm5eh3cm0pr\Windows10Universal.exe"));
        assert!(!is_store_roblox(r"C:\Program Files\WindowsApps\Microsoft.MinecraftUWP_1.0_x64__8wekyb3d8bbwe\Minecraft.Windows.exe"));
    }
}
