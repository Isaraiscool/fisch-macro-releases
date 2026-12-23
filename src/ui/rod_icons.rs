// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Every rod in Fisch with its icon, for the rod pickers. The names (`assets/rods/rods.txt`) and the 48 px icons, all
//! on one sheet in the same order (`assets/rods/rods.png`), come from the Fisch wiki (2026-12-22).

use eframe::egui::{self, Color32, ColorImage, Context, Pos2, Rect, TextureHandle, TextureOptions, Ui, Vec2};
use std::sync::LazyLock;

const SHEET: &[u8] = include_bytes!("../../assets/rods/rods.png");
const COLUMNS: usize = 20;

static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| include_str!("../../assets/rods/rods.txt").lines().map(str::trim).filter(|name| !name.is_empty()).collect());

/// Every rod's name, in alphabetical order.
pub fn names() -> &'static [&'static str] {
    &NAMES
}

fn find(name: &str) -> Option<usize> {
    NAMES.iter().position(|rod| rod.eq_ignore_ascii_case(name.trim()))
}

/// The choices of a rod picker: `none` for no rod, then every rod. A rod the list lacks (newer than this version) is
/// added at the top when the Equipment Bag shows it or it is the one picked.
pub fn choices<'a>(none: &'a str, owned: &'a [String], picked: &'a str) -> Vec<&'a str> {
    let mut all = vec![none];
    for rod in owned.iter().map(String::as_str).chain([picked.trim()]) {
        if !rod.is_empty() && find(rod).is_none() && !all.contains(&rod) {
            all.push(rod);
        }
    }
    all.extend(names());
    all
}

/// The part of the sheet that holds icon `index`.
fn cell(index: usize) -> Rect {
    let rows = NAMES.len().div_ceil(COLUMNS);
    let size = Vec2::new(1.0 / COLUMNS as f32, 1.0 / rows as f32);
    let at = Pos2::new((index % COLUMNS) as f32 * size.x, (index / COLUMNS) as f32 * size.y);
    Rect::from_min_size(at, size)
}

fn sheet(ctx: &Context) -> Option<TextureHandle> {
    let id = egui::Id::NULL.with("rod-icons");
    if let Some(handle) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(handle);
    }
    let data = eframe::icon_data::from_png_bytes(SHEET).ok()?;
    let size = [usize::try_from(data.width).ok()?, usize::try_from(data.height).ok()?];
    let handle = ctx.load_texture("rod-icons", ColorImage::from_rgba_unmultiplied(size, &data.rgba), TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// Paints the rod's icon into `rect`. False when `name` is not a rod with an icon.
pub fn paint(ui: &Ui, rect: Rect, name: &str) -> bool {
    let (Some(index), Some(sheet)) = (find(name), sheet(ui.ctx())) else { return false };
    ui.painter().image(sheet.id(), rect, cell(index), Color32::WHITE);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rod_has_a_filled_cell_on_the_sheet() {
        let data = eframe::icon_data::from_png_bytes(SHEET).expect("the sheet decodes");
        let (width, rows) = (data.width as usize, NAMES.len().div_ceil(COLUMNS));
        assert_eq!((width, data.height as usize), (COLUMNS * 48, rows * 48));
        for (index, name) in NAMES.iter().enumerate() {
            let (left, top) = (index % COLUMNS * 48, index / COLUMNS * 48);
            let filled = (0..48 * 48).filter(|i| data.rgba[((top + i / 48) * width + left + i % 48) * 4 + 3] > 40).count();
            assert!(filled > 60, "{name} has only {filled} pixels");
        }
    }

    #[test]
    fn the_names_are_whole_and_differ() {
        assert!(NAMES.len() > 280);
        let mut seen: Vec<String> = NAMES.iter().map(|name| name.to_lowercase()).collect();
        seen.dedup();
        assert_eq!(seen.len(), NAMES.len());
        for rod in ["Noiseform", "Castbound", "Sunken Rod", "Pinion's Aria", "Bloomspire: Blooming Splendor"] {
            assert!(find(rod).is_some(), "{rod}");
        }
    }

    #[test]
    fn a_rod_the_list_lacks_is_offered_first() {
        let owned = ["Noiseform".to_string(), "Brand New Rod".to_string()];
        let all = choices("Pick a rod", &owned, "Older Rod");
        assert_eq!(all[..3], ["Pick a rod", "Brand New Rod", "Older Rod"]);
        assert_eq!(all.len(), NAMES.len() + 3);
        assert_eq!(choices("Pick a rod", &owned, "Brand New Rod").len(), NAMES.len() + 2);
    }
}
