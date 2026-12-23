// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use super::theme;
use super::widgets::{self, Icon};
use crate::applog;
use crate::cli;
use crate::explorer::{self, Branch, Node};
use crate::instance::Game;
use crate::offsets::Offsets;
use crate::process;
use eframe::egui;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Shortcuts at the top of the window: label and path from the DataModel.
const ROOTS: [(&str, &str); 4] = [
    ("DataModel", "DataModel"),
    ("Workspace", "Workspace"),
    ("PlayerGui", "LocalPlayer.PlayerGui"),
    ("Character", "Character"),
];
const WATCH_SEEDS: [&str; 2] = ["LocalPlayer.PlayerGui.reel", "Character"];
/// The details pane is re-read this often.
const DETAILS_EVERY: Duration = Duration::from_millis(250);
/// Roblox is checked and attached this often while the window is open.
const ATTACH_EVERY: Duration = Duration::from_secs(5);
/// The offsets API is asked at most this often for one Roblox build.
const ASK_API_EVERY: Duration = Duration::from_secs(60);

/// What the attach thread answers: the pid and the offsets that fit, and the build the API was asked for.
struct Attached {
    found: Result<(u32, Offsets), String>,
    asked: Option<String>,
}

/// True when the offsets API may be asked for `build` now: another build, or long enough after the last request.
fn may_ask_api(last: Option<&(String, Instant)>, build: &str, now: Instant) -> bool {
    last.is_none_or(|(asked, at)| asked != build || now.saturating_duration_since(*at) >= ASK_API_EVERY)
}
const TITLE_HEIGHT: f32 = 30.0;
const MARGIN: egui::Margin = egui::Margin::symmetric(12, 8);
const TREE_HEIGHT: f32 = 240.0;
const HITS_HEIGHT: f32 = 120.0;

/// A click, collected while the frame is drawn and applied after it.
enum Action {
    Root(&'static str),
    Search,
    Select(Node),
    ExportSelected,
    ExportWatched,
    AddWatch,
    RemoveWatch(usize),
}

/// Draws the tree rows. Clicks are collected in `actions`.
struct TreeView<'a> {
    game: &'a Game,
    selected: Option<usize>,
    actions: Vec<Action>,
}

impl TreeView<'_> {
    fn branch(&mut self, ui: &mut egui::Ui, branch: &mut Branch) {
        ui.horizontal(|ui| {
            let can_open = branch.node.child_count > 0;
            let mark = if branch.open { "-" } else { "+" };
            if ui.add_enabled(can_open, egui::Button::new(mark).small()).clicked() {
                let game = self.game;
                branch.toggle(|addr| explorer::load_children(game, addr));
            }
            let label = format!("{}  {}", branch.node.name, branch.node.class);
            if ui.selectable_label(self.selected == Some(branch.node.addr), label).clicked() {
                self.actions.push(Action::Select(branch.node.clone()));
            }
        });
        if branch.open {
            ui.indent(branch.node.addr, |ui| {
                for child in branch.children_mut() {
                    self.branch(ui, child);
                }
            });
        }
    }
}

/// The memory explorer window. It only reads Roblox memory.
pub struct ExplorerApp {
    game: Option<Game>,
    /// An attach running on its own thread.
    attaching: Option<Receiver<Attached>>,
    next_attach: Instant,
    /// The build the offsets API was last asked for, and when.
    asked_api: Option<(String, Instant)>,
    message: String,
    root: Option<Branch>,
    selected: Option<Node>,
    details: String,
    details_at: Option<Instant>,
    query: String,
    hits: Vec<(String, Node)>,
    searching: Option<Receiver<Vec<(String, Node)>>>,
    watch: Vec<String>,
    watch_input: String,
}

impl Default for ExplorerApp {
    fn default() -> Self {
        Self {
            game: None,
            attaching: None,
            next_attach: Instant::now(),
            asked_api: None,
            message: "Looking for Roblox...".into(),
            root: None,
            selected: None,
            details: String::new(),
            details_at: None,
            query: String::new(),
            hits: Vec::new(),
            searching: None,
            watch: WATCH_SEEDS.iter().map(|path| path.to_string()).collect(),
            watch_input: String::new(),
        }
    }
}

impl ExplorerApp {
    /// Attaches when Roblox is running, and drops the connection when its process is gone.
    fn keep_attached(&mut self, now: Instant) {
        self.poll_attach();
        if now < self.next_attach || self.attaching.is_some() {
            return;
        }
        self.next_attach = now + ATTACH_EVERY;
        let pid = self.game.as_ref().map(|game| game.process.pid);
        if let Some(pid) = pid {
            if process::find_pid(process::ROBLOX_EXE) != Some(pid) {
                self.drop_game("Roblox closed. Waiting for Roblox...");
            }
            return;
        }
        self.start_attach(now);
    }

    /// Finds Roblox and its offsets on a worker thread, so a slow offsets download never freezes the window.
    /// The offsets saved for the running build are used as they are; the API is asked at most once a minute per build.
    fn start_attach(&mut self, now: Instant) {
        let (sender, receiver) = mpsc::channel();
        let last = self.asked_api.clone();
        std::thread::spawn(move || {
            let attempt = cli::attach_sparing(|build| may_ask_api(last.as_ref(), build, now));
            let found = attempt.game.map(|game| (game.process.pid, game.offsets.clone()));
            let _ = sender.send(Attached { found, asked: attempt.asked });
        });
        self.attaching = Some(receiver);
    }

    /// Takes the worker thread's answer and opens this thread's own handle, because a `Game` is not `Send`.
    fn poll_attach(&mut self) {
        let Some(receiver) = &self.attaching else { return };
        let answer = match receiver.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Attached { found: Err("Could not attach to Roblox.".into()), asked: None },
        };
        self.attaching = None;
        if let Some(build) = answer.asked {
            self.asked_api = Some((build, Instant::now()));
        }
        let attached = answer.found.and_then(|(pid, offsets)| {
            let process = process::Process::attach(pid)?;
            Ok(Game { process, offsets })
        });
        match attached {
            Ok(game) => {
                self.game = Some(game);
                self.message = String::new();
                self.set_root(ROOTS[0].1);
            }
            Err(reason) => self.message = reason,
        }
    }

    fn drop_game(&mut self, reason: &str) {
        self.game = None;
        self.root = None;
        self.selected = None;
        self.details.clear();
        self.details_at = None;
        self.hits.clear();
        self.searching = None;
        self.message = reason.into();
    }

    /// Makes the instance at `path` the top of the tree and opens it.
    fn set_root(&mut self, path: &str) {
        let Some(game) = &self.game else { return };
        self.root = game.resolve(path).map(|addr| {
            let mut branch = Branch::new(explorer::describe(game, addr));
            branch.toggle(|parent| explorer::load_children(game, parent));
            branch
        });
        if self.root.is_none() {
            self.message = format!("{path} is not in the tree yet.");
        }
        self.selected = None;
        self.details_at = None;
    }

    fn select(&mut self, node: Node) {
        self.selected = Some(node);
        self.details_at = None;
    }

    /// Runs the search on a worker thread. The worker attaches its own handle, because a `Game` is not `Send`.
    fn start_search(&mut self) {
        let (Some(game), Some(root)) = (&self.game, self.root.as_ref().map(|branch| branch.node.addr)) else {
            return;
        };
        let (pid, offsets, query) = (game.process.pid, game.offsets.clone(), self.query.clone());
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let hits = process::Process::attach(pid).map_or_else(
                |_| Vec::new(),
                |process| explorer::search(&Game { process, offsets }, root, &query),
            );
            let _ = sender.send(hits);
        });
        self.hits.clear();
        self.searching = Some(receiver);
    }

    fn poll_search(&mut self) {
        let Some(receiver) = &self.searching else { return };
        match receiver.try_recv() {
            Ok(hits) => {
                self.hits = hits;
                self.searching = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.searching = None,
        }
    }

    /// Re-reads the selected instance's details, at most every `DETAILS_EVERY`.
    fn refresh_details(&mut self, now: Instant) {
        let (Some(game), Some(node)) = (&self.game, &self.selected) else { return };
        if self.details_at.is_some_and(|at| now.duration_since(at) < DETAILS_EVERY) {
            return;
        }
        self.details = game.details(node.addr, &node.class);
        self.details_at = Some(now);
    }

    fn export_selected(&mut self) {
        let (Some(game), Some(node)) = (&self.game, &self.selected) else {
            self.message = "Select an instance first.".into();
            return;
        };
        let text = explorer::export_subtree(game, node.addr);
        let label = node.name.clone();
        self.save_dump(&label, &text);
    }

    fn export_watched(&mut self) {
        let Some(game) = &self.game else {
            self.message = "Not attached to Roblox.".into();
            return;
        };
        let text = explorer::export_watched(game, &self.watch);
        self.save_dump("watched", &text);
    }

    fn save_dump(&mut self, label: &str, text: &str) {
        let file_name = explorer::dump_file_name(label, &applog::local_timestamp());
        self.message = match explorer::write_dump(&file_name, text) {
            Ok(path) => format!("Wrote {}", path.display()),
            Err(error) => format!("Could not write the dump: {error}"),
        };
    }

    fn add_watch(&mut self) {
        let path = self.watch_input.trim().to_string();
        if !path.is_empty() && !self.watch.contains(&path) {
            self.watch.push(path);
        }
        self.watch_input.clear();
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Root(path) => self.set_root(path),
            Action::Search => self.start_search(),
            Action::Select(node) => self.select(node),
            Action::ExportSelected => self.export_selected(),
            Action::ExportWatched => self.export_watched(),
            Action::AddWatch => self.add_watch(),
            Action::RemoveWatch(index) => {
                self.watch.remove(index);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        let drag = ui.interact(ui.max_rect(), ui.scope_id().with("drag"), egui::Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(f32::from(MARGIN.left));
            ui.label(egui::RichText::new("Memory explorer").font(theme::medium(theme::BODY)).color(theme::text()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if widgets::icon_button(ui, Icon::Close).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let Some(game) = &self.game else {
            widgets::warning(ui, self.message.as_str());
            return;
        };
        let mut actions = Vec::new();
        ui.horizontal_wrapped(|ui| {
            for (label, path) in ROOTS {
                if ui.small_button(label).clicked() {
                    actions.push(Action::Root(path));
                }
            }
        });
        ui.horizontal(|ui| {
            let width = ui.available_width() - 64.0;
            let field = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("search name or class").desired_width(width));
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.small_button("Search").clicked() || enter {
                actions.push(Action::Search);
            }
        });
        if self.searching.is_some() {
            ui.colored_label(theme::dim(), "searching...");
        }
        egui::ScrollArea::vertical().id_salt("hits").max_height(HITS_HEIGHT).show(ui, |ui| {
            for (path, node) in &self.hits {
                let text = format!("{path}  [{}]", node.class);
                if ui.selectable_label(false, text).clicked() {
                    actions.push(Action::Select(node.clone()));
                }
            }
        });
        let mut view = TreeView { game, selected: self.selected.as_ref().map(|node| node.addr), actions: Vec::new() };
        egui::ScrollArea::vertical()
            .id_salt("tree")
            .max_height(TREE_HEIGHT)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(root) = self.root.as_mut() {
                    view.branch(ui, root);
                }
            });
        actions.append(&mut view.actions);
        self.details_section(ui, &mut actions);
        self.watch_section(ui, &mut actions);
        ui.separator();
        ui.colored_label(theme::dim(), self.message.as_str());
        for action in actions {
            self.apply(action);
        }
    }

    fn details_section(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(node) = &self.selected else { return };
        ui.separator();
        ui.label(format!("{}  [{}]", node.name, node.class));
        ui.colored_label(theme::dim(), format!("0x{:X}   children {}", node.addr, node.child_count));
        if !self.details.is_empty() {
            ui.label(self.details.as_str());
        }
        if ui.small_button("Export subtree").clicked() {
            actions.push(Action::ExportSelected);
        }
    }

    fn watch_section(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.separator();
        ui.colored_label(theme::dim(), "WATCH");
        for (index, path) in self.watch.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(path.as_str());
                if ui.small_button("x").clicked() {
                    actions.push(Action::RemoveWatch(index));
                }
            });
        }
        ui.horizontal(|ui| {
            let width = ui.available_width() - 48.0;
            ui.add(egui::TextEdit::singleline(&mut self.watch_input).hint_text("dotted path").desired_width(width));
            if ui.small_button("Add").clicked() {
                actions.push(Action::AddWatch);
            }
        });
        if ui.small_button("Export watched").clicked() {
            actions.push(Action::ExportWatched);
        }
    }
}

impl ExplorerApp {
    /// Draws the whole explorer window into `ui`: its own window, or a second viewport of the main window.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let now = Instant::now();
        self.keep_attached(now);
        self.poll_search();
        self.refresh_details(now);
        ui.ctx().request_repaint_after(DETAILS_EVERY);
        let bare = egui::Frame::new().fill(theme::black());
        egui::Panel::top("explorer-title")
            .exact_size(TITLE_HEIGHT)
            .frame(bare)
            .show_separator_line(false)
            .show(ui, |ui| self.title_bar(ui));
        egui::CentralPanel::default().frame(bare.inner_margin(MARGIN)).show(ui, |ui| self.body(ui));
        let edge = ui.ctx().content_rect();
        ui.painter().rect_stroke(edge, 0, egui::Stroke::new(1.0, theme::outline()), egui::StrokeKind::Inside);
    }
}

impl eframe::App for ExplorerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offsets_api_is_asked_once_a_minute_per_build() {
        let t0 = Instant::now();
        assert!(may_ask_api(None, "version-a", t0));
        let last = ("version-a".to_string(), t0);
        assert!(!may_ask_api(Some(&last), "version-a", t0 + Duration::from_secs(59)));
        assert!(may_ask_api(Some(&last), "version-a", t0 + ASK_API_EVERY));
        assert!(may_ask_api(Some(&last), "version-b", t0 + Duration::from_secs(5)), "a new build is asked for at once");
    }
}
