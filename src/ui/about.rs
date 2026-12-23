// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The About tab: name, version, credits, licence, the not-affiliated line, the font's licence
//! and the full licence agreement.

use crate::update::{Status, Updater};
use super::theme;
use super::widgets::{self, ButtonSpec, Emphasis};
use eframe::egui::{self, RichText, Ui};

pub const APP_NAME: &str = "Lurebound";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const CREDITS: &str = "Made by Isara.";
const LICENCE: &str = "Copyright (C) 2026 Isara. Free software under the GNU General Public License, \
version 3, with no warranty. The source code is on GitHub: Isaraiscool/lurebound-fisch-macro.";
const THIRD_PARTY: &str = "Built with open-source libraries (egui, serde, ureq and others) under their own \
licences, listed in THIRD_PARTY_LICENSES.txt.";
const NOT_AFFILIATED: &str = "Unofficial fan project. Not affiliated with, made, endorsed or supported by \
Roblox Corporation, the developers of Fisch, or OpenMacro.";
const FONT_LINE: &str = "Geist font by Vercel, SIL Open Font License 1.1";
const AGREEMENT: &str = include_str!("../../LICENSE");
const SECTION_GAP: f32 = 8.0;
const UPDATE_BUTTON_HEIGHT: f32 = 28.0;
const BULLET: &str = "  - ";
/// The agreement is wrapped at 80 columns: a line at least this long was cut by the wrap.
const WRAPPED_AT: usize = 60;

/// Draws the tab. True when Update now was pressed.
pub fn show(ui: &mut Ui, updater: &Updater, busy: bool) -> bool {
    let mut install = false;
    egui::ScrollArea::vertical().id_salt("about").auto_shrink([false, false]).show(ui, |ui| {
        ui.label(widgets::title(APP_NAME, theme::white()));
        ui.label(widgets::dim(format!("Version {VERSION}")));
        install = update_line(ui, updater, busy);
        ui.add_space(SECTION_GAP);
        paragraph(ui, CREDITS);
        paragraph(ui, LICENCE);
        ui.add_space(SECTION_GAP);
        paragraph(ui, NOT_AFFILIATED);
        ui.add_space(SECTION_GAP);
        egui::CollapsingHeader::new("Open-source licences").show(ui, |ui| {
            paragraph(ui, THIRD_PARTY);
            paragraph(ui, FONT_LINE);
        });
        egui::CollapsingHeader::new("Licence agreement").show(ui, |ui| {
            for line in reflow(AGREEMENT) {
                paragraph(ui, &line);
            }
        });
    });
    install
}

/// Where the update check stands. True when Update now was pressed.
fn update_line(ui: &mut Ui, updater: &Updater, busy: bool) -> bool {
    match updater.status() {
        Status::Checking => {
            ui.label(widgets::dim("Looking for updates..."));
        }
        Status::UpToDate => {
            ui.label(widgets::dim("Up to date"));
        }
        Status::Unknown(_) => {
            ui.label(widgets::dim("Updates could not be checked"));
        }
        Status::Available(version) => {
            ui.label(widgets::value(format!("Version {version} is out")));
        }
        Status::Downloading(version) => {
            ui.label(widgets::dim(format!("Downloading update {version}...")));
        }
        Status::Ready(version) => {
            return update_ready(ui, &version, busy);
        }
        Status::Failed(why) => {
            widgets::warning(ui, &format!("Update failed: {why}"));
        }
    }
    false
}

/// The note and the button shown once an update is downloaded and checked. The button cannot be pressed while
/// the macro is busy. True when it was pressed.
pub fn update_ready(ui: &mut Ui, version: &str, busy: bool) -> bool {
    ui.add(egui::Label::new(widgets::dim(ready_text(version, busy))).wrap());
    let emphasis = if busy { Emphasis::Disabled } else { Emphasis::Outline };
    let size = egui::vec2(ui.available_width(), UPDATE_BUTTON_HEIGHT);
    widgets::button(ui, &ButtonSpec { label: "Update now", emphasis, size }).clicked() && !busy
}

fn ready_text(version: &str, busy: bool) -> String {
    if busy {
        format!("Update {version} ready: stop the macro to install it")
    } else {
        format!("Update {version} ready: {APP_NAME} closes and opens again")
    }
}

fn paragraph(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(theme::text())).wrap());
}

fn is_rule(line: &str) -> bool {
    !line.is_empty() && line.chars().all(|c| c == '-')
}

/// Joins the licence file's hard-wrapped lines back into paragraphs so they wrap to the window.
/// Every word and every line of dashes is kept, in order. A line continues the one before it
/// only when that line was long enough to have been wrapped and this one is not a list item.
pub fn reflow(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut wrapped = false;
    for line in text.lines() {
        let trimmed = line.trim();
        let joins = wrapped && !trimmed.is_empty() && !is_rule(trimmed) && !line.starts_with(BULLET);
        match out.last_mut() {
            Some(last) if joins => {
                last.push(' ');
                last.push_str(trimmed);
            }
            _ => out.push(trimmed.to_string()),
        }
        wrapped = line.len() >= WRAPPED_AT && !is_rule(trimmed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<&str> {
        text.split_whitespace().collect()
    }

    #[test]
    fn the_agreement_keeps_every_word_in_order() {
        let shown = reflow(AGREEMENT).join("\n");
        assert_eq!(words(&shown), words(AGREEMENT));
    }

    #[test]
    fn the_agreement_is_bundled_whole() {
        assert!(AGREEMENT.trim_start().starts_with("GNU GENERAL PUBLIC LICENSE"));
        assert!(AGREEMENT.contains("END OF TERMS AND CONDITIONS"));
    }

    #[test]
    fn wrapped_lines_join_and_list_items_stay_apart() {
        let long = "a line that is long enough to have been cut by the eighty column wrap";
        let text = format!("Title\n-----\n{long}\nits end\n  - {long}\n    continues\n  - item two\n\nlast");
        let shown = reflow(&text);
        let expected = vec![
            "Title".to_string(),
            "-----".to_string(),
            format!("{long} its end"),
            format!("- {long} continues"),
            "- item two".to_string(),
            String::new(),
            "last".to_string(),
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn a_ready_update_says_to_stop_a_busy_macro_first() {
        assert!(ready_text("1.2.0", true).contains("stop the macro"));
        assert!(!ready_text("1.2.0", false).contains("stop the macro"));
    }

    #[test]
    fn the_about_texts_name_what_they_must() {
        assert!(LICENCE.contains("version 3") && LICENCE.contains("no warranty"));
        for name in ["Not affiliated", "Roblox Corporation", "developers of Fisch", "OpenMacro"] {
            assert!(NOT_AFFILIATED.contains(name), "{name}");
        }
        assert_eq!(FONT_LINE, "Geist font by Vercel, SIL Open Font License 1.1");
        assert!(THIRD_PARTY.contains("THIRD_PARTY_LICENSES.txt"));
    }
}
