// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Finds the two offsets that move with every Roblox build, `FakeDataModelPointer` and `VisualEnginePointer`,
//! by reading the running game. The layout offsets (where a name or a parent sits inside an object) change far
//! less often and are taken from another build.
//!
//! Read-only: the program's own data sections are read for pointers, and each pointer is followed the way the
//! rest of the program follows it. One that ends at an object whose class reads "DataModel" and that passes the
//! same check as downloaded offsets is the answer; anything else is passed over.

use std::collections::HashSet;

use crate::instance::Game;
use crate::process::{Process, is_user_pointer};

const DATA_MODEL: &str = "FakeDataModelPointer";
const ENGINE: &str = "VisualEnginePointer";

const HEADER_BYTES: usize = 0x1000;
const SECTION_BYTES: usize = 40;
const MAX_SECTIONS: usize = 96;
const SECTION_EXECUTE: u32 = 0x2000_0000;
const SECTION_READ: u32 = 0x4000_0000;
const SECTION_WRITE: u32 = 0x8000_0000;
/// Read at once. A block that cannot be read whole is read page by page.
const BLOCK: usize = 0x1_0000;
const PAGE: usize = 0x1000;
/// More data than this is not a program's data section.
const MAX_SECTION: usize = 0x1000_0000;

/// Where the two pointers sit, from the program's load address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub data_model: usize,
    pub engine: usize,
    /// Every place that held the DataModel's pointer; `data_model` is the first.
    pub choices: Vec<usize>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The writable data sections in a program's headers: (offset from the load address, size).
fn data_sections(header: &[u8]) -> Option<Vec<(usize, usize)>> {
    if header.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(header, 0x3C)? as usize;
    if header.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let count = u16_at(header, pe + 6)?.min(MAX_SECTIONS);
    let first = pe + 24 + u16_at(header, pe + 20)?;
    let mut sections = Vec::new();
    for index in 0..count {
        let row = first + index * SECTION_BYTES;
        let (size, start, flags) = (u32_at(header, row + 8)? as usize, u32_at(header, row + 12)? as usize, u32_at(header, row + 36)?);
        let data = flags & SECTION_EXECUTE == 0 && flags & SECTION_READ != 0 && flags & SECTION_WRITE != 0;
        if data && (1..=MAX_SECTION).contains(&size) {
            sections.push((start, size));
        }
    }
    Some(sections)
}

/// Every aligned value in the data sections that looks like a pointer: (offset from the load address, value).
fn pointers(process: &Process, sections: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut buffer = vec![0u8; BLOCK];
    let mut keep = |at: usize, bytes: &[u8]| {
        for (index, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
            let value = usize::from_le_bytes(*chunk);
            if is_user_pointer(value) && value.is_multiple_of(8) {
                found.push((at + index * 8, value));
            }
        }
    };
    for &(start, size) in sections {
        for at in (start..start + size).step_by(BLOCK) {
            let length = BLOCK.min(start + size - at);
            if process.read_bytes(process.base + at, &mut buffer[..length]) {
                keep(at, &buffer[..length]);
                continue;
            }
            for page in (0..length).step_by(PAGE) {
                let part = PAGE.min(length - page);
                if process.read_bytes(process.base + at + page, &mut buffer[..part]) {
                    keep(at + page, &buffer[..part]);
                }
            }
        }
    }
    found
}

/// Finds both pointers with the layout offsets in `game` and puts them there. The old values are not used.
pub fn find(game: &mut Game) -> Result<Found, String> {
    let mut header = vec![0u8; HEADER_BYTES];
    if !game.process.read_bytes(game.process.base, &mut header) {
        return Err("the program's header cannot be read".into());
    }
    let sections = data_sections(&header).ok_or("the program's header makes no sense")?;
    let pointers = pointers(&game.process, &sections);
    log::debug!("Offset finder: {} data sections, {} pointers", sections.len(), pointers.len());
    find_among(game, &pointers)
}

fn find_among(game: &mut Game, pointers: &[(usize, usize)]) -> Result<Found, String> {
    let layout = |game: &Game, key: &str| game.offsets.get(key).copied().ok_or(format!("the layout has no {key}"));
    let wrapper_to_model = layout(game, "FakeDataModelToDataModel")?;
    let engine_to_wrapper = layout(game, "VisualEngineToDataModel1")?;
    let engine_wrapper_to_model = layout(game, "VisualEngineToDataModel2")?;
    game.offsets.remove(DATA_MODEL);
    game.offsets.remove(ENGINE);

    // Roblox keeps more than one DataModel (the menu has its own). The engine draws the one being played, so it
    // is found first and says which DataModel is wanted.
    let mut tried = HashSet::new();
    let mut why = "no pointer leads to a render engine".to_string();
    let mut engine = None;
    for &(at, candidate) in pointers {
        if !tried.insert(candidate) {
            continue;
        }
        let wrapper = game.process.read_ptr(candidate.wrapping_add(engine_to_wrapper));
        if !is_user_pointer(wrapper) {
            continue;
        }
        let model = game.process.read_ptr(wrapper.wrapping_add(engine_wrapper_to_model));
        if !is_user_pointer(model) || game.class(model) != "DataModel" {
            continue;
        }
        game.offsets.insert(ENGINE.into(), at);
        if game.viewport_size().is_none() {
            why = "a render engine was found but its window size makes no sense".into();
        } else if let Err(reason) = game.probe() {
            why = format!("a render engine was found but its game does not check out: {reason}");
        } else {
            engine = Some((at, model));
            break;
        }
        game.offsets.remove(ENGINE);
    }
    let (engine, model) = engine.ok_or(why)?;

    let leads_there: Vec<usize> = pointers
        .iter()
        .filter(|&&(_, wrapper)| game.process.read_ptr(wrapper.wrapping_add(wrapper_to_model)) == model)
        .map(|&(at, _)| at)
        .collect();
    log::debug!("Offset finder: engine at {engine:x}, DataModel at any of {leads_there:x?}");
    let data_model = *leads_there.first().ok_or("no pointer leads to the DataModel the engine draws")?;
    game.offsets.insert(DATA_MODEL.into(), data_model);
    game.probe()?;
    Ok(Found { data_model, engine, choices: leads_there })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(rows: &[(u32, u32, u32)]) -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_BYTES];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3C] = 0x80;
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x86] = rows.len() as u8;
        bytes[0x94] = 0xF0;
        for (index, (size, start, flags)) in rows.iter().enumerate() {
            let row = 0x80 + 24 + 0xF0 + index * SECTION_BYTES;
            bytes[row + 8..row + 12].copy_from_slice(&size.to_le_bytes());
            bytes[row + 12..row + 16].copy_from_slice(&start.to_le_bytes());
            bytes[row + 36..row + 40].copy_from_slice(&flags.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn only_writable_data_that_is_not_code_is_searched() {
        let code = SECTION_READ | SECTION_EXECUTE;
        let bytes = header(&[(0x100, 0x1000, code), (0x200, 0x2000, SECTION_READ), (0x300, 0x3000, SECTION_READ | SECTION_WRITE)]);
        assert_eq!(data_sections(&bytes), Some(vec![(0x3000, 0x300)]));
    }

    #[test]
    fn a_header_that_is_not_a_program_gives_nothing() {
        assert_eq!(data_sections(&[0u8; 64]), None);
        assert_eq!(data_sections(b"MZ"), None);
        let mut cut = header(&[(0x300, 0x3000, SECTION_READ | SECTION_WRITE)]);
        cut.truncate(0x90);
        assert_eq!(data_sections(&cut), None);
    }
}
