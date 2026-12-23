// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Windows calls behind the performance helper. Each handle is opened for one call with only the rights
//! that call needs, and closed after. No memory is written and no thread is suspended.

use super::boost::{Layout, ProcessControl};
use super::threads::ThreadControl;
use std::ffi::c_void;

type RawHandle = *mut c_void;

const PROCESS_SET_INFORMATION: u32 = 0x0200;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const THREAD_SET_INFORMATION: u32 = 0x0020;
const THREAD_QUERY_INFORMATION: u32 = 0x0040;
const THREAD_QUERY_LIMITED_INFORMATION: u32 = 0x0800;
const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
const INVALID_HANDLE: RawHandle = -1isize as RawHandle;
const RELATION_PROCESSOR_CORE: u32 = 0;
const RELATION_CACHE: u32 = 2;
const RELATION_ALL: u32 = 0xFFFF;

/// THREADENTRY32.
#[repr(C)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    tid: u32,
    owner_pid: u32,
    base_priority: i32,
    delta_priority: i32,
    flags: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> RawHandle;
    fn CloseHandle(handle: RawHandle) -> i32;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> RawHandle;
    fn GetPriorityClass(process: RawHandle) -> u32;
    fn SetPriorityClass(process: RawHandle, class: u32) -> i32;
    fn GetProcessAffinityMask(process: RawHandle, process_mask: *mut usize, system_mask: *mut usize) -> i32;
    fn SetProcessAffinityMask(process: RawHandle, mask: usize) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> RawHandle;
    fn Thread32First(snapshot: RawHandle, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snapshot: RawHandle, entry: *mut ThreadEntry) -> i32;
    fn GetThreadTimes(thread: RawHandle, creation: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn SetThreadAffinityMask(thread: RawHandle, mask: usize) -> usize;
    fn GetLogicalProcessorInformationEx(relation: u32, buffer: *mut u8, length: *mut u32) -> i32;
}

/// A handle closed when dropped.
struct Owned(RawHandle);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

fn open_process(pid: u32, access: u32) -> Result<Owned, u32> {
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() { Err(last_error()) } else { Ok(Owned(handle)) }
}

fn open_thread(tid: u32, access: u32) -> Result<Owned, u32> {
    let handle = unsafe { OpenThread(access, 0, tid) };
    if handle.is_null() { Err(last_error()) } else { Ok(Owned(handle)) }
}

fn affinity_of(handle: RawHandle) -> Result<u64, u32> {
    let (mut process, mut system) = (0usize, 0usize);
    if unsafe { GetProcessAffinityMask(handle, &mut process, &mut system) } == 0 {
        return Err(last_error());
    }
    Ok(process as u64)
}

fn set_affinity_of(handle: RawHandle, mask: u64) -> Result<(), u32> {
    let mask = usize::try_from(mask).map_err(|_| 87u32)?;
    if unsafe { SetProcessAffinityMask(handle, mask) } == 0 { Err(last_error()) } else { Ok(()) }
}

/// The real thing.
pub struct Windows;

impl ProcessControl for Windows {
    fn priority(&mut self, pid: u32) -> Result<u32, u32> {
        let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        match unsafe { GetPriorityClass(process.0) } {
            0 => Err(last_error()),
            class => Ok(class),
        }
    }

    fn set_priority(&mut self, pid: u32, class: u32) -> Result<(), u32> {
        let process = open_process(pid, PROCESS_SET_INFORMATION)?;
        if unsafe { SetPriorityClass(process.0, class) } == 0 { Err(last_error()) } else { Ok(()) }
    }

    fn affinity(&mut self, pid: u32) -> Result<u64, u32> {
        let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        affinity_of(process.0)
    }

    fn set_affinity(&mut self, pid: u32, mask: u64) -> Result<(), u32> {
        let process = open_process(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?;
        set_affinity_of(process.0, mask)
    }

    fn own_affinity(&mut self) -> Result<u64, u32> {
        affinity_of(unsafe { GetCurrentProcess() })
    }

    fn set_own_affinity(&mut self, mask: u64) -> Result<(), u32> {
        set_affinity_of(unsafe { GetCurrentProcess() }, mask)
    }
}

impl ThreadControl for Windows {
    fn threads(&mut self, pid: u32) -> Vec<u32> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE || snapshot.is_null() {
            return Vec::new();
        }
        let snapshot = Owned(snapshot);
        let mut entry = ThreadEntry { size: size_of::<ThreadEntry>() as u32, usage: 0, tid: 0, owner_pid: 0, base_priority: 0, delta_priority: 0, flags: 0 };
        let mut tids = Vec::new();
        let mut more = unsafe { Thread32First(snapshot.0, &mut entry) } != 0;
        while more {
            if entry.owner_pid == pid {
                tids.push(entry.tid);
            }
            entry.size = size_of::<ThreadEntry>() as u32;
            more = unsafe { Thread32Next(snapshot.0, &mut entry) } != 0;
        }
        tids
    }

    fn cpu_time(&mut self, tid: u32) -> Option<u64> {
        let thread = open_thread(tid, THREAD_QUERY_LIMITED_INFORMATION).ok()?;
        let (mut creation, mut exit, mut kernel, mut user) = (0u64, 0u64, 0u64, 0u64);
        (unsafe { GetThreadTimes(thread.0, &mut creation, &mut exit, &mut kernel, &mut user) } != 0).then(|| kernel + user)
    }

    fn set_affinity(&mut self, tid: u32, mask: u64) -> Result<u64, u32> {
        let thread = open_thread(tid, THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION)?;
        let mask = usize::try_from(mask).map_err(|_| 87u32)?;
        match unsafe { SetThreadAffinityMask(thread.0, mask) } {
            0 => Err(last_error()),
            before => Ok(before as u64),
        }
    }
}

/// The CPU masks of each L3 cache and of each physical core in processor group 0, read from Windows.
pub fn cpu_layout() -> Option<Layout> {
    let mut length = 0u32;
    unsafe { GetLogicalProcessorInformationEx(RELATION_ALL, std::ptr::null_mut(), &mut length) };
    if length == 0 {
        return None;
    }
    let mut buffer = vec![0u8; length as usize];
    if unsafe { GetLogicalProcessorInformationEx(RELATION_ALL, buffer.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    buffer.truncate(length as usize);
    let (l3, cores) = parse_layout(&buffer);
    Layout::from_masks(&l3, &cores)
}

/// The L3 and core masks (group 0) in a SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX list.
fn parse_layout(buffer: &[u8]) -> (Vec<u64>, Vec<u64>) {
    let u16_at = |at: usize| buffer.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| buffer.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u64_at = |at: usize| buffer.get(at..at + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
    let (mut l3, mut cores) = (Vec::new(), Vec::new());
    let mut at = 0usize;
    while let (Some(relation), Some(size)) = (u32_at(at), u32_at(at + 4)) {
        let size = size as usize;
        if size == 0 {
            break;
        }
        match relation {
            // CACHE_RELATIONSHIP: Level at 8, GroupMask (Mask, Group) at 40.
            RELATION_CACHE if buffer.get(at + 8) == Some(&3) && u16_at(at + 48) == Some(0) => l3.extend(u64_at(at + 40)),
            // PROCESSOR_RELATIONSHIP: GroupMask[0] (Mask, Group) at 32.
            RELATION_PROCESSOR_CORE if u16_at(at + 40) == Some(0) => cores.extend(u64_at(at + 32)),
            _ => {}
        }
        at += size;
    }
    (l3, cores)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_a_cpu_layout() {
        let layout = cpu_layout().expect("Windows lists the caches");
        assert_ne!(layout.roblox, 0);
        assert_eq!(layout.main_core & layout.roblox, layout.main_core);
    }

    #[test]
    fn the_parser_reads_cache_and_core_records() {
        let mut buffer = Vec::new();
        // A core record of CPUs 0-1, 48 bytes.
        let mut core = vec![0u8; 48];
        core[..4].copy_from_slice(&RELATION_PROCESSOR_CORE.to_le_bytes());
        core[4..8].copy_from_slice(&48u32.to_le_bytes());
        core[32..40].copy_from_slice(&0b11u64.to_le_bytes());
        buffer.extend(core);
        // An L3 record of CPUs 0-15 and an L2 record, 56 bytes each.
        for (level, mask) in [(3u8, 0xFFFFu64), (2, 0b11)] {
            let mut cache = vec![0u8; 56];
            cache[..4].copy_from_slice(&RELATION_CACHE.to_le_bytes());
            cache[4..8].copy_from_slice(&56u32.to_le_bytes());
            cache[8] = level;
            cache[40..48].copy_from_slice(&mask.to_le_bytes());
            buffer.extend(cache);
        }
        assert_eq!(parse_layout(&buffer), (vec![0xFFFF], vec![0b11]));
    }
}
