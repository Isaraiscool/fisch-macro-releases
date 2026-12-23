// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The Log tab: the macro's own log lines of this session, newest at the bottom.

use super::theme;
use super::widgets;
use crate::applog::{self, LogLine, RING_LIMIT};
use eframe::egui::{self, Align, Layout, RichText, Sense, Ui, UiBuilder, Vec2};
use log::Level;
use std::collections::VecDeque;

const ROW_HEIGHT: f32 = 16.0;
const ROW_GAP: f32 = 1.0;
const CELL_GAP: f32 = 6.0;
const MARK_SIZE: f32 = 12.0;

/// True for the lines drawn in white with the warning triangle: warnings and errors.
pub fn is_warning(level: Level) -> bool {
    level <= Level::Warn
}

/// Start of the informational lines that are only useful when debugging the macro. They stay in macro.log.
const INTERNAL_PREFIXES: [&str; 17] = [
    "Roblox log",
    "Offsets source",
    "Saved offsets",
    "Attached to Roblox pid",
    "Aquarium step:",
    "Star at",
    "Tick interval",
    "dry run:",
    "Catch row written",
    "Offsets: asking",
    "Offsets for build",
    "Discord: queued",
    "Discord: message sent",
    "GUI check failed",
    "Roblox process",
    "Auto aquarium: wrote the open window",
    "The mouse release that",
];

/// True when the Log tab shows the line to a player. Warnings and errors are always shown; of the rest the
/// internal bookkeeping lines are hidden. The log file keeps every line.
pub fn is_player_line(line: &LogLine) -> bool {
    if line.level <= Level::Warn {
        return true;
    }
    let message = line.message.as_str();
    let reel_mark = message.contains(" at ") && (message.ends_with(": hit") || message.ends_with(": dodged"));
    !reel_mark && !INTERNAL_PREFIXES.iter().any(|prefix| message.starts_with(prefix))
}

/// The GUI's copy of the session's log lines, capped at `RING_LIMIT`.
#[derive(Default)]
pub struct LogView {
    lines: VecDeque<LogLine>,
}

impl LogView {
    /// Copies the lines logged since the last call.
    pub fn pull(&mut self) {
        let seen = self.lines.back().map_or(0, |line| line.seq);
        self.absorb(applog::lines_after(seen));
    }

    /// Adds newer lines and drops the oldest ones past the cap.
    pub fn absorb(&mut self, newer: Vec<LogLine>) {
        self.lines.extend(newer);
        let extra = self.lines.len().saturating_sub(RING_LIMIT);
        self.lines.drain(..extra);
    }

    /// The lines a player sees, oldest first. Debug mode shows every line.
    fn shown(&self, debug: bool) -> Vec<&LogLine> {
        self.lines.iter().filter(|line| debug || is_player_line(line)).collect()
    }

    /// The newest `count` lines, every one including the internal ones, as macro.log has them, oldest first.
    pub fn newest(&self, count: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(count);
        self.lines.iter().skip(skip).map(|line| format!("{} {} {}", line.timestamp, line.level, line.message)).collect()
    }

    /// Draws the log. True when Copy bug report was clicked; `copied` shows that the last click worked.
    pub fn show(&self, ui: &mut Ui, debug: bool, copied: bool) -> bool {
        let shown = self.shown(debug);
        let mut report = false;
        ui.horizontal(|ui| {
            widgets::caption(ui, "Activity log");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if copied { "Copied" } else { "Copy bug report" };
                report = ui
                    .small_button(label)
                    .on_hover_text("Copies the version, status, bug codes and the last log lines, to send with a bug report")
                    .clicked();
                ui.label(widgets::dim(format!("{} lines", shown.len())));
            });
        });
        widgets::hairline(ui);
        if shown.is_empty() {
            ui.label(widgets::dim("Nothing logged in this session yet."));
            return report;
        }
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        let list = egui::ScrollArea::vertical().id_salt("log").auto_shrink([false, false]).stick_to_bottom(true);
        list.show_rows(ui, ROW_HEIGHT, shown.len(), |ui, range| {
            for line in &shown[range] {
                row(ui, line);
            }
        });
        report
    }
}

/// One line: the time, the warning triangle for a warning, and the message cut to the width.
/// Hovering shows the whole message.
fn row(ui: &mut Ui, line: &LogLine) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let mut cells = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
    cells.spacing_mut().item_spacing.x = CELL_GAP;
    cells.label(widgets::dim(applog::time_of_day(&line.timestamp)));
    let warning = is_warning(line.level);
    if warning {
        let (mark, _) = cells.allocate_exact_size(Vec2::splat(MARK_SIZE), Sense::hover());
        widgets::paint_warning(&cells, mark.center());
    }
    let color = if warning { theme::white() } else { theme::text() };
    let message = RichText::new(line.message.as_str()).font(theme::regular(theme::SMALL)).color(color);
    cells.add(egui::Label::new(message).truncate());
    response.on_hover_text(line.message.as_str());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(seq: u64, level: Level) -> LogLine {
        LogLine { seq, timestamp: "2026-12-17 14:03:09.120".into(), level, message: format!("line {seq}") }
    }

    #[test]
    fn the_view_keeps_the_newest_thousand_lines() {
        let mut view = LogView::default();
        view.absorb((1..=600).map(|seq| line(seq, Level::Info)).collect());
        assert_eq!(view.lines.len(), 600);
        view.absorb((601..=1_250).map(|seq| line(seq, Level::Info)).collect());
        assert_eq!(view.lines.len(), RING_LIMIT);
        assert_eq!(view.lines.front().map(|line| line.seq), Some(251));
        assert_eq!(view.lines.back().map(|line| line.seq), Some(1_250));
        view.absorb(Vec::new());
        assert_eq!(view.lines.len(), RING_LIMIT);
    }

    fn said(level: Level, message: &str) -> LogLine {
        LogLine { seq: 1, timestamp: "2026-12-17 14:03:09.120".into(), level, message: message.into() }
    }

    #[test]
    fn internal_lines_are_hidden_and_player_lines_stay() {
        let hidden = [
            "Roblox log: joined place 1",
            "Roblox log: this universe is not Fisch",
            "Offsets source: bundled",
            "Saved offsets for this build",
            "Attached to Roblox pid 12, build version-1, offsets ok",
            "Aquarium step: press Use on Fish Food",
            "Star at 0.42: hit",
            "Tick interval: 4.00 ms on average",
        ];
        for message in hidden {
            assert!(!is_player_line(&said(Level::Info, message)), "{message} should be hidden");
        }
        let shown = [
            "Caught Trout 2.3kg",
            "Hunt Detect: Whales started",
            "Auto aquarium: fed and closed the window",
            "Rod: Noiseform",
            "Macro started with the Dynamic config",
        ];
        for message in shown {
            assert!(is_player_line(&said(Level::Info, message)), "{message} should be shown");
        }
        // A warning is shown even when it looks internal.
        assert!(is_player_line(&said(Level::Warn, "Roblox log: disconnected")));
        assert!(is_player_line(&said(Level::Error, "Aquarium step: broke")));
    }

    #[test]
    fn the_line_count_reflects_what_is_shown() {
        let mut view = LogView::default();
        view.absorb(vec![said(Level::Info, "Aquarium step: x"), said(Level::Info, "Caught Trout"), said(Level::Warn, "Oops")]);
        assert_eq!(view.lines.len(), 3);
        assert_eq!(view.shown(false).len(), 2);
        let text = crate::ui::headless_text(|ui| { view.show(ui, false, false); });
        assert!(text.contains("2 lines"), "{text}");
        assert_eq!(view.shown(true).len(), 3, "debug mode shows every line");
    }

    #[test]
    fn warnings_and_errors_are_marked_and_info_is_not() {
        assert!(is_warning(Level::Warn));
        assert!(is_warning(Level::Error));
        assert!(!is_warning(Level::Info));
    }

    #[test]
    fn the_tab_draws_an_empty_and_a_full_log() {
        let ctx = egui::Context::default();
        let mut view = LogView::default();
        crate::ui::draw_headless(&ctx, |ui| { view.show(ui, false, false); });
        let levels = [Level::Info, Level::Warn, Level::Error];
        view.absorb((1..=1_000).map(|seq| line(seq, levels[seq as usize % 3])).collect());
        crate::ui::draw_headless(&ctx, |ui| { view.show(ui, false, false); });
    }
}
