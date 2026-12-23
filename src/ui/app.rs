// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The main window. It never blocks: it copies the worker's `Snapshot` under a short lock and sends `Command`s.

use super::appraise_tab::{self, AppraiseView};
use super::enchant_tab;
use super::rod_tab;
use super::log_tab::LogView;
use super::main_tab::{self, MainAction, MainView};
use super::preview::{self, PreviewView};
use super::icons;
use super::widgets::{self, Icon};
use super::settings_tab::SettingsAction;
use super::{about, advanced_tab, settings_tab, theme};
use crate::applog;
use crate::bugcode::{self, BugCode};
use crate::hotkey::{self, HotkeyAction, HotkeyHandle};
use crate::settings::{self, Settings};
use crate::worker::{self, Command, Snapshot, WorkerHandle};
use eframe::egui::{self, Align, Layout, Sense, Stroke, StrokeKind, ViewportCommand, WindowLevel};
use std::path::PathBuf;

pub const WINDOW_SIZE: [f32; 2] = [460.0, 360.0];
#[cfg(feature = "dev-tools")]
pub const EXPLORER_SIZE: [f32; 2] = [520.0, 640.0];
#[cfg(feature = "dev-tools")]
pub const EXPLORER_TITLE: &str = "fisch-macro explorer";
/// How far the new tab's content starts below its place, in points.
const TAB_SLIDE: f32 = 10.0;
const TITLE_HEIGHT: f32 = 32.0;
const TABS_HEIGHT: f32 = 28.0;
pub const SIDE_MARGIN: i8 = 14;
const TITLE_SIZE: f32 = 13.0;
/// The logo left of the name in the title strip.
const LOGO_SIZE: f32 = 18.0;
/// How solid the window is while it runs, out of 255.
const RUNNING_OPACITY: u8 = 140;
/// Bug codes of this session kept for the bug report.
const CODES_KEPT: usize = 30;
/// Log lines in the bug report.
const REPORT_LOG_LINES: usize = 80;
/// How long Copy bug report reads "Copied" after a click, in seconds.
const COPIED_SHOWN_S: f64 = 2.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Main,
    Rod,
    Enchant,
    Appraise,
    Log,
    Settings,
    Advanced,
    About,
}

const TABS: [(Tab, &str); 8] = [
    (Tab::Main, "Main"),
    (Tab::Rod, "Rod"),
    (Tab::Enchant, "Enchant"),
    (Tab::Appraise, "Appraise"),
    (Tab::Log, "Log"),
    (Tab::Settings, "Settings"),
    (Tab::Advanced, "Advanced"),
    (Tab::About, "About"),
];

pub fn window_level(always_on_top: bool) -> WindowLevel {
    if always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }
}

/// Whether the window is see-through: while something runs, and while Proactive mode waits for a cast with the
/// mouse somewhere else.
fn see_through(running: bool, waiting: bool, mouse_over: bool) -> bool {
    running || (waiting && !mouse_over)
}

pub struct MainApp {
    settings: Settings,
    /// The window lets clicks through to the game and is see-through while the macro, a harpoon hunt or auto
    /// enchant runs, so the game under it can still be clicked and seen. F1 still stops it.
    click_through: bool,
    own_window: crate::window::OwnWindow,
    /// The window was made see-through and is not back to solid yet.
    own_window_dimmed: bool,
    /// The settings the worker and settings.json already have.
    applied: Settings,
    settings_dir: PathBuf,
    tab: Tab,
    /// The tab whose content is drawn, and when it was switched to (egui time). None: no animation yet.
    shown: Tab,
    switched_at: Option<f64>,
    /// A problem on the GUI's side: a hotkey that is taken, or settings that could not be saved.
    notice: Option<String>,
    /// The Noiseform symbol last announced by a warning. The zone with it is the target.
    wanted_symbol: Option<u64>,
    /// This session's log lines, for the Log tab.
    log: LogView,
    /// The bug codes shown in the last frame, to log each one as it shows up.
    codes_now: Vec<BugCode>,
    /// The bug codes of this session with the time each showed, for the bug report.
    codes_seen: Vec<(String, BugCode)>,
    /// When Copy bug report was last clicked (egui time), to show "Copied" for a moment.
    report_copied_at: Option<f64>,
    hotkeys: HotkeyHandle,
    worker: WorkerHandle,
    /// The check for a newer version, and its download once the player asks for it.
    updater: crate::update::Updater,
    /// Proactive mode was just picked (or the app opened in it): watching starts by itself once the worker has
    /// the settings and Roblox is attached. F1 and Pause still stop it.
    auto_watch: bool,
    /// The light/dark switch under way: when it began, where the button is, and the palette it goes to.
    theme_wipe: Option<(std::time::Instant, egui::Pos2, bool)>,
}

impl MainApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings) -> Self {
        theme::apply(&cc.egui_ctx);
        theme::set_light(&cc.egui_ctx, settings.light_mode);
        widgets::set_reduce_motion(&cc.egui_ctx, settings.reduce_motion);
        let repaint = cc.egui_ctx.clone();
        let settings_dir = settings::default_dir();
        crate::perf::start();
        let worker = worker::spawn(settings.clone(), Box::new(move || repaint.request_repaint()));
        let commands = worker.commands.clone();
        let bindings = vec![
            (settings.hotkey, HotkeyAction::ToggleMacro),
            (settings.export_hotkey, HotkeyAction::ExportWatched),
        ];
        let hotkeys = hotkey::spawn(
            bindings,
            Box::new(move |action| {
                let command = match action {
                    HotkeyAction::ToggleMacro => Command::Toggle,
                    HotkeyAction::ExportWatched => Command::ExportWatched,
                };
                let _ = commands.send(command);
            }),
        );
        let notice = hotkeys.failures().first().map(|error| format!("Hotkey not set: {error}"));
        let settings_proactive = settings.mode == settings::Mode::Proactive;
        Self {
            applied: settings.clone(),
            settings,
            settings_dir,
            tab: Tab::Main,
            shown: Tab::Main,
            switched_at: None,
            click_through: false,
            own_window: crate::window::OwnWindow::default(),
            own_window_dimmed: false,
            notice,
            wanted_symbol: None,
            log: LogView::default(),
            codes_now: Vec::new(),
            codes_seen: Vec::new(),
            report_copied_at: None,
            hotkeys,
            worker,
            auto_watch: settings_proactive,
            theme_wipe: None,
            updater: crate::update::Updater::start(env!("CARGO_PKG_VERSION"), {
                let ctx = cc.egui_ctx.clone();
                std::sync::Arc::new(move || ctx.request_repaint())
            }),
        }
    }

    /// A copy of what the worker last published. The lock is held only for the copy.
    fn snapshot(&self) -> Snapshot {
        match self.worker.snapshot.lock() {
            Ok(shared) => shared.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Starts Proactive watching once, after Proactive was picked, as soon as it can start.
    fn start_watching(&mut self, snapshot: &Snapshot) {
        let proactive = self.settings.mode == settings::Mode::Proactive && !self.settings.auto_appraise;
        if !self.auto_watch || !proactive {
            self.auto_watch &= proactive;
            return;
        }
        // The worker must have Proactive mode before the start.
        if self.settings != self.applied || snapshot.attach != worker::AttachStatus::Attached {
            return;
        }
        self.auto_watch = false;
        if !snapshot.is_running() {
            log::info!("Proactive: picked, watching starts by itself");
            self.send(Command::Start);
        }
    }

    fn send(&self, command: Command) {
        let _ = self.worker.commands.send(command);
    }

    /// Remembers the symbol a Noiseform warning announces, for as long as beams are read.
    fn track_warning(&mut self, snapshot: &Snapshot) {
        match &snapshot.beams {
            Some(beams) => self.wanted_symbol = beams.warnings.last().copied().or(self.wanted_symbol),
            None => self.wanted_symbol = None,
        }
    }

    fn preview(&self, snapshot: &Snapshot) -> Option<PreviewView> {
        let reel = snapshot.status.reel?;
        let zones = snapshot.beams.as_ref().map_or_else(Vec::new, |beams| preview::target_zones(beams, self.wanted_symbol));
        Some(PreviewView { reel, zones })
    }

    fn title_strip(&mut self, ui: &mut egui::Ui) {
        let drag = ui.interact(ui.max_rect(), ui.scope_id().with("drag"), Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(f32::from(SIDE_MARGIN));
            if let Some(logo) = icons::texture(ui.ctx(), icons::Image::Logo) {
                ui.add(egui::Image::new(&logo).fit_to_exact_size(egui::Vec2::splat(LOGO_SIZE)));
            }
            let name = egui::RichText::new(about::APP_NAME)
                .font(theme::medium(TITLE_SIZE))
                .color(theme::white())
                .extra_letter_spacing(theme::TITLE_TRACKING);
            ui.label(name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add_space(6.0);
                if widgets::icon_button(ui, Icon::Close).on_hover_text("Close").clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
                if widgets::icon_button(ui, Icon::Minimize).on_hover_text("Minimize").clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                let pin = if self.settings.always_on_top { Icon::Pinned } else { Icon::Unpinned };
                let pin_hint = if self.settings.always_on_top { "Always on top: on (click to turn off)" } else { "Always on top: off (click to turn on)" };
                if widgets::icon_button(ui, pin).on_hover_text(pin_hint).clicked() {
                    self.settings.always_on_top = !self.settings.always_on_top;
                }
                let (theme_icon, hint) = if self.settings.light_mode { (Icon::Sun, "Light mode (click for dark)") } else { (Icon::Moon, "Dark mode (click for light)") };
                let button = widgets::icon_button(ui, theme_icon).on_hover_text(hint);
                if button.clicked() && widgets::reduce_motion() {
                    // Reduce motion: the colours switch at once, with no wipe.
                    self.settings.light_mode = !self.settings.light_mode;
                } else if button.clicked() && self.theme_wipe.is_none() {
                    self.theme_wipe = Some((std::time::Instant::now(), button.rect.center(), !self.settings.light_mode));
                }
            });
        });
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(f32::from(SIDE_MARGIN));
            let shown = shown_tabs(self.settings.advanced_mode);
            if !shown.iter().any(|(tab, _)| *tab == self.tab) {
                self.tab = if self.tab == Tab::Advanced { Tab::Settings } else { Tab::Main };
            }
            // The strip keeps the same margin on the right as on the left.
            let room = egui::Vec2::new(ui.available_width() - f32::from(SIDE_MARGIN), ui.available_height());
            ui.allocate_ui(room, |ui| widgets::tabs(ui, &mut self.tab, &shown));
        });
        let edge = ui.max_rect();
        ui.painter().hline(edge.x_range(), edge.bottom() - 0.5, Stroke::new(1.0, theme::hairline()));
    }

    /// Logs each bug code as it shows up in the window and keeps it for the bug report.
    fn track_codes(&mut self, snapshot: &Snapshot) {
        let codes = bugcode::shown(snapshot, self.notice.as_deref());
        for code in codes.iter().filter(|code| !self.codes_now.contains(code)) {
            log::warn!("Bug code {}: {}", code.code, code.meaning);
            let time = applog::time_of_day(&applog::local_timestamp()).to_string();
            if self.codes_seen.len() == CODES_KEPT {
                self.codes_seen.remove(0);
            }
            self.codes_seen.push((time, *code));
        }
        self.codes_now = codes;
    }

    /// Puts the bug report on the clipboard.
    fn copy_report(&mut self, ctx: &egui::Context, snapshot: &Snapshot) {
        self.log.pull();
        let log = self.log.newest(REPORT_LOG_LINES);
        let time = applog::local_timestamp();
        let mode = match self.settings.mode {
            settings::Mode::Rod => "Rod fishing",
            settings::Mode::Harpoon => "Harpoon",
            settings::Mode::Proactive => "Proactive",
        };
        // Deep logs only: which reel files to send along. Paths only.
        let files = if self.settings.debug_mode { crate::reeltrace::report_lines(&settings::default_dir()) } else { Vec::new() };
        let parts = bugcode::ReportParts { version: env!("CARGO_PKG_VERSION"), time: &time, mode, seen: &self.codes_seen, log: &log, files: &files };
        ctx.copy_text(bugcode::report(snapshot, self.notice.as_deref(), &parts));
        log::info!("Bug report copied to the clipboard");
    }

    /// Starts the kept update's installer and closes the app; the installer opens it again.
    fn install_update(&self, ctx: &egui::Context) {
        if self.updater.install_now(&self.settings_dir, env!("CARGO_PKG_VERSION")) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn main_tab(&mut self, ui: &mut egui::Ui, snapshot: &Snapshot) {
        if let crate::update::Status::Ready(version) = self.updater.status() {
            if about::update_ready(ui, &version, is_busy(snapshot)) {
                self.install_update(ui.ctx());
            }
            ui.add_space(main_tab::SECTION_GAP);
        }
        let view = MainView {
            snapshot,
            settings: &self.settings,
            preview: self.preview(snapshot),
            notice: self.notice.as_deref(),
        };
        // The frame rate line moves on its own.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        match main_tab::show(ui, &view) {
            Some(MainAction::Start) => self.send(Command::Start),
            Some(MainAction::Stop) => self.send(Command::Stop),
            Some(MainAction::RetryOffsets) => self.send(Command::RetryOffsets),
            Some(MainAction::Switch(config)) => self.settings.active = config,
            Some(MainAction::Mode(mode)) => {
                let was = self.settings.mode;
                if mode == settings::Mode::Proactive && was != mode {
                    self.auto_watch = true;
                } else if was == settings::Mode::Proactive && mode != was && snapshot.proactive.is_some() {
                    self.send(Command::Stop);
                }
                self.settings.mode = mode;
            }
            Some(MainAction::Target(target)) => self.settings.harpoon_target = target,
            Some(MainAction::AppraiseMode(on)) => self.settings.auto_appraise = on,
            Some(MainAction::ShootFirst(list)) => self.settings.harpoon_priority_fish = list,
            None => {}
        }
    }

    /// Applies whatever changed in `settings` this frame: hotkeys, window level, the worker and settings.json.
    fn apply_changes(&mut self, ctx: &egui::Context) {
        if self.settings == self.applied || ctx.input(|input| input.pointer.any_down()) {
            return;
        }
        self.rebind(HotkeyAction::ToggleMacro);
        self.rebind(HotkeyAction::ExportWatched);
        if self.settings.debug_mode != self.applied.debug_mode {
            crate::applog::set_debug(self.settings.debug_mode);
            log::info!("Debug mode {}", if self.settings.debug_mode { "on" } else { "off" });
        }
        if self.settings.always_on_top != self.applied.always_on_top {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(window_level(self.settings.always_on_top)));
        }
        if macro_settings_differ(&self.settings, &self.applied) {
            self.send(Command::SetSettings(Box::new(self.settings.clone())));
        }
        if let Err(error) = self.settings.save_to(&self.settings_dir) {
            self.notice = Some(format!("Settings were not saved: {error}"));
        }
        self.applied = self.settings.clone();
    }

    /// Moves one hotkey to its new key. If Windows refuses the key, the old one is kept and shown again.
    fn rebind(&mut self, action: HotkeyAction) {
        let (wanted, held) = match action {
            HotkeyAction::ToggleMacro => (self.settings.hotkey, &mut self.applied.hotkey),
            HotkeyAction::ExportWatched => (self.settings.export_hotkey, &mut self.applied.export_hotkey),
        };
        if wanted == *held {
            return;
        }
        match self.hotkeys.rebind(action, wanted) {
            Ok(()) => self.notice = None,
            Err(error) => {
                self.notice = Some(format!("Hotkey not changed: {error}"));
                match action {
                    HotkeyAction::ToggleMacro => self.settings.hotkey = *held,
                    HotkeyAction::ExportWatched => self.settings.export_hotkey = *held,
                }
            }
        }
    }
}

/// The frame a tab's content is drawn in, under the title and tab strips.
fn body_frame() -> egui::Frame {
    egui::Frame::new().fill(theme::black()).inner_margin(egui::Margin::symmetric(SIDE_MARGIN, 12))
}

/// The tabs in the strip: Advanced only in Advanced mode.
fn shown_tabs(advanced_mode: bool) -> Vec<(Tab, &'static str)> {
    TABS.into_iter()
        .filter(|(tab, _)| match tab {
            Tab::Advanced => advanced_mode,
            _ => true,
        })
        .collect()
}

/// How far a tab switch is, 0 to 1. A switch that never happened is done.
fn tab_progress(switched_at: Option<f64>, now: f64) -> f32 {
    switched_at.map_or(1.0, |start| ((now - start) as f32 / widgets::TAB_ANIMATION_SECS).clamp(0.0, 1.0))
}

/// True when something the worker uses changed: everything but the settings of this window alone. A new setting
/// reaches the worker unless it is named here; a list of the worker's own settings once missed the rod rules.
fn macro_settings_differ(a: &Settings, b: &Settings) -> bool {
    let same_window = Settings {
        hotkey: a.hotkey,
        export_hotkey: a.export_hotkey,
        always_on_top: a.always_on_top,
        light_mode: a.light_mode,
        reduce_motion: a.reduce_motion,
        debug_mode: a.debug_mode,
        advanced_mode: a.advanced_mode,
        performance_boost: a.performance_boost,
        split_roblox_threads: a.split_roblox_threads,
        sections_open: a.sections_open,
        ..b.clone()
    };
    *a != same_window
}

/// How long the circle takes to cover the window, and how long the new palette then takes to show through it.
const WIPE_GROW: std::time::Duration = std::time::Duration::from_millis(380);
const WIPE_FADE: std::time::Duration = std::time::Duration::from_millis(160);

impl MainApp {
    /// The Settings tab grows the window downward until every open section shows, up to half the screen's height;
    /// every other tab has the normal height.
    fn fit_height(&mut self, ctx: &egui::Context) {
        let now = ctx.content_rect().height();
        let wanted = match (self.tab, settings_tab::missing_height(ctx)) {
            (Tab::Settings, Some(missing)) => {
                // At most half the screen's height.
                let screen = ctx.input(|input| input.viewport().monitor_size).map_or(540.0, |size| size.y / 2.0);
                (now + missing).clamp(WINDOW_SIZE[1], screen.max(WINDOW_SIZE[1]))
            }
            _ => WINDOW_SIZE[1],
        };
        if (wanted - now).abs() > 1.0 {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::Vec2::new(WINDOW_SIZE[0], wanted.round())));
        }
    }

    /// The light/dark switch: a circle in the new background colour grows smoothly out of the button until it
    /// covers the window, the palette changes under it, and the circle fades away.
    fn paint_theme_wipe(&mut self, ctx: &egui::Context) {
        let Some((started, center, light)) = self.theme_wipe else { return };
        let elapsed = started.elapsed();
        let screen = ctx.content_rect();
        let new_background = if light { egui::Color32::WHITE } else { egui::Color32::BLACK };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("theme-wipe")));
        if elapsed < WIPE_GROW {
            let reach = [screen.left_top(), screen.right_top(), screen.left_bottom(), screen.right_bottom()]
                .iter()
                .map(|corner| corner.distance(center))
                .fold(0.0, f32::max);
            let t = elapsed.as_secs_f32() / WIPE_GROW.as_secs_f32();
            // Ease in and out, so the circle starts and ends softly.
            let eased = t * t * (3.0 - 2.0 * t);
            painter.circle_filled(center, reach * eased, new_background);
        } else {
            if self.settings.light_mode != light {
                self.settings.light_mode = light;
                theme::set_light(ctx, light);
            }
            let faded = (elapsed - WIPE_GROW).as_secs_f32() / WIPE_FADE.as_secs_f32();
            if faded >= 1.0 {
                self.theme_wipe = None;
                return;
            }
            painter.rect_filled(screen, 0.0, new_background.gamma_multiply(1.0 - faded));
        }
        ctx.request_repaint();
    }
}

impl eframe::App for MainApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.settings.reduce_motion != widgets::reduce_motion() {
            widgets::set_reduce_motion(ui.ctx(), self.settings.reduce_motion);
        }
        if self.settings.light_mode != theme::is_light() {
            theme::set_light(ui.ctx(), self.settings.light_mode);
        }
        self.paint_theme_wipe(ui.ctx());
        let snapshot = self.snapshot();
        self.start_watching(&snapshot);
        // Proactive mode waiting for a cast keeps the window clickable, so Pause can be pressed: it is see-through
        // until the mouse is over it.
        let waiting = snapshot.proactive.is_some() && snapshot.status.phase == crate::fishing::Phase::Off;
        let running = snapshot.is_running() && !waiting;
        if running != self.click_through {
            self.click_through = running;
            ui.ctx().send_viewport_cmd(ViewportCommand::MousePassthrough(running));
        }
        // Set every frame while it runs: the window's style is rewritten when clicks are let through.
        let dim = see_through(running, waiting, ui.input(|input| input.pointer.has_pointer()));
        if dim || self.own_window_dimmed {
            self.own_window.set_opacity(if dim { RUNNING_OPACITY } else { u8::MAX });
            self.own_window_dimmed = dim;
        }
        self.track_warning(&snapshot);
        self.track_codes(&snapshot);
        let bare = egui::Frame::new().fill(theme::black());
        egui::Panel::top("title")
            .exact_size(TITLE_HEIGHT)
            .frame(bare)
            .show_separator_line(false)
            .show(ui, |ui| self.title_strip(ui));
        egui::Panel::top("tabs")
            .exact_size(TABS_HEIGHT)
            .frame(bare)
            .show_separator_line(false)
            .show(ui, |ui| self.tab_strip(ui));
        let body = body_frame();
        let mut settings_action = None;
        let mut enchant_clicked = false;
        let mut test_run = None;
        let now = ui.input(|input| input.time);
        if self.tab != self.shown {
            self.shown = self.tab;
            self.switched_at = Some(now);
        }
        let progress = tab_progress(self.switched_at, now);
        if progress < 1.0 {
            ui.ctx().request_repaint();
        }
        let eased = widgets::ease_out(progress);
        egui::CentralPanel::default().frame(body).show(ui, |ui| {
            ui.set_opacity(eased);
            ui.add_space(TAB_SLIDE * (1.0 - eased));
            match self.tab {
                Tab::Main => self.main_tab(ui, &snapshot),
                Tab::Rod => test_run = rod_tab::show(ui, &mut self.settings, &snapshot.owned_rods),
                Tab::Log => {
                    self.log.pull();
                    let copied = self.report_copied_at.is_some_and(|at| now - at < COPIED_SHOWN_S);
                    if copied {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    if self.log.show(ui, self.settings.debug_mode, copied) {
                        self.copy_report(ui.ctx(), &snapshot);
                        self.report_copied_at = Some(now);
                    }
                }
                Tab::Enchant => {
                    if enchant_tab::show(ui, &mut self.settings, &snapshot) {
                        enchant_clicked = true;
                    }
                }
                Tab::Appraise => {
                    let view = AppraiseView {
                        running: snapshot.appraising,
                        status: snapshot.appraise_status.as_deref(),
                        note: snapshot.note.as_deref(),
                        hotkey: self.settings.hotkey,
                    };
                    appraise_tab::show(ui, &mut self.settings, view);
                }
                Tab::Settings => settings_action = settings_tab::show(ui, &mut self.settings),
                Tab::Advanced => advanced_tab::show(ui, &mut self.settings),
                Tab::About => {
                    if about::show(ui, &self.updater, is_busy(&snapshot)) {
                        self.install_update(ui.ctx());
                    }
                }
            }
        });
        if progress >= 1.0 {
            self.fit_height(ui.ctx());
        }
        let edge = ui.ctx().content_rect();
        ui.painter().rect_stroke(edge, 0, Stroke::new(1.0, theme::outline()), StrokeKind::Inside);
        self.apply_changes(ui.ctx());
        crate::perf::set_wanted(self.settings.performance_boost, self.settings.split_roblox_threads);
        // After the changes are applied, so the worker tests the webhook that is in the field now.
        if settings_action == Some(SettingsAction::TestDiscord) {
            self.send(Command::TestDiscord);
        }
        // After the changes are applied, so the worker rolls for the targets that are in the field now.
        if enchant_clicked {
            self.send(Command::Enchant);
        }
        if let Some(run) = test_run {
            self.send(Command::Test(run));
        }
    }

    fn on_exit(&mut self) {
        self.send(Command::Shutdown);
        // Puts Roblox's priority, CPUs and threads back as they were.
        crate::perf::stop();
    }
}

/// The macro or a job of its own is on, so the app must not close for an update.
fn is_busy(snapshot: &Snapshot) -> bool {
    snapshot.is_running() || snapshot.chore.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ConfigName, FunctionKey};

    #[test]
    fn a_waiting_proactive_window_is_see_through_until_the_mouse_is_over_it() {
        assert!(see_through(false, true, false) && !see_through(false, true, true));
        assert!(see_through(true, false, true), "a running macro lets clicks through, so the mouse does not matter");
        assert!(!see_through(false, false, false), "nothing runs: solid");
    }

    #[test]
    fn hotkeys_and_pinning_are_not_macro_settings() {
        let base = Settings::default();
        let mut other = base.clone();
        other.hotkey = FunctionKey::F6;
        other.always_on_top = !base.always_on_top;
        assert!(!macro_settings_differ(&base, &other));
        other.active = ConfigName::Precise;
        assert!(macro_settings_differ(&base, &other));
    }

    #[test]
    fn appraise_mode_its_rules_and_the_nuke_switch_reach_the_worker() {
        let base = Settings::default();
        assert!(macro_settings_differ(&base, &Settings { auto_appraise: !base.auto_appraise, ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { appraise_mutations: vec!["Albino".into()], ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { appraise_cap: base.appraise_cap + 1, ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { auto_nuke_balance: !base.auto_nuke_balance, ..base.clone() }));
    }

    #[test]
    fn the_rod_swapper_its_rules_and_the_fish_to_shoot_first_reach_the_worker() {
        let base = Settings::default();
        let rule = crate::settings::RodRule { rod: "Trident Rod".into(), ..Default::default() };
        let profile = crate::settings::RodProfile { rod: "Castbound".into(), ..Default::default() };
        assert!(macro_settings_differ(&base, &Settings { rod_swap: !base.rod_swap, ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { rod_rules: vec![rule], ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { rod_profiles: vec![profile], ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { harpoon_priority_fish: vec!["Megalodon".into()], ..base.clone() }));
    }

    #[test]
    fn a_changed_config_value_is_a_macro_setting() {
        let base = Settings::default();
        let mut other = base.clone();
        other.dynamic.reel.aggressiveness = 0.9;
        assert!(macro_settings_differ(&base, &other));
    }

    #[test]
    fn the_enchant_settings_are_macro_settings() {
        let base = Settings::default();
        assert!(macro_settings_differ(&base, &Settings { enchant_targets: "Storming".into(), ..base.clone() }));
        assert!(macro_settings_differ(&base, &Settings { enchant_max_rolls: base.enchant_max_rolls + 1, ..base.clone() }));
    }

    #[test]
    fn the_aquarium_settings_are_macro_settings() {
        let base = Settings::default();
        let switched = Settings { auto_aquarium: !base.auto_aquarium, ..base.clone() };
        assert!(macro_settings_differ(&base, &switched));
        let buying = Settings { aquarium_buy_food: !base.aquarium_buy_food, ..base.clone() };
        assert!(macro_settings_differ(&base, &buying));
    }

    #[test]
    fn the_offsets_settings_are_macro_settings() {
        let base = Settings::default();
        let custom = Settings { offsets_custom_url: "https://example.invalid/{version}.json".into(), ..base.clone() };
        assert!(macro_settings_differ(&base, &custom));
        let switched = Settings { offsets_openmacro: !base.offsets_openmacro, ..base.clone() };
        assert!(macro_settings_differ(&base, &switched));
    }

    #[test]
    fn given_any_changed_discord_setting_when_compared_then_it_is_a_macro_setting() {
        let base = Settings::default();
        let changed = [
            Settings { discord_webhook: settings::Secret("https://discord.com/api/webhooks/1/token".into()), ..base.clone() },
            Settings { discord_ping_user_id: "123456789012345678".into(), ..base.clone() },
            Settings { ping_hunts: !base.ping_hunts, ..base.clone() },
            Settings { ping_events: !base.ping_events, ..base.clone() },
            Settings { ping_rare_catches: !base.ping_rare_catches, ..base.clone() },
            Settings { rare_chance: base.rare_chance + 1, ..base.clone() },
            Settings { ping_session_summary: !base.ping_session_summary, ..base.clone() },
        ];
        for other in &changed {
            assert!(macro_settings_differ(&base, other));
        }
    }

    /// Lays out `body` as the window draws a tab's content, at the window's real size and over a few frames so
    /// the layout settles. Returns every shape that reaches past the right edge of the tab's content (the window
    /// less its side margin), or back over its left margin, named by its own text or the text on its row.
    fn past_the_right_edge(body: impl FnMut(&mut egui::Ui)) -> Vec<String> {
        let edge = WINDOW_SIZE[0] - f32::from(SIDE_MARGIN) + 0.5;
        let start = f32::from(SIDE_MARGIN) - 0.5;
        let flat = laid_out(body);
        let texts: Vec<(egui::Rect, String)> = flat
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some((shape.visual_bounding_rect(), text.galley.text().to_string())),
                _ => None,
            })
            .collect();
        flat.iter()
            .map(|shape| (shape, shape.visual_bounding_rect()))
            // The panels' own backgrounds span the whole window; the content starts inside the left margin.
            .filter(|(_, rect)| rect.is_finite() && rect.left() > 0.5 && (rect.right() > edge || rect.left() < start))
            .map(|(shape, rect)| {
                let name = match shape {
                    egui::Shape::Text(text) => text.galley.text().to_string(),
                    _ => texts
                        .iter()
                        .filter(|(row, _)| row.y_range().intersects(rect.y_range()))
                        .map(|(_, text)| text.clone())
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                format!("spans {:.1}..{:.1}, outside {start:.1}..{edge:.1}, on the row of: {name}", rect.left(), rect.right())
            })
            .collect()
    }

    /// Lays out `body` like `past_the_right_edge` does and returns every shape drawn, flattened.
    fn laid_out(mut body: impl FnMut(&mut egui::Ui)) -> Vec<egui::Shape> {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::from(WINDOW_SIZE));
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let bare = egui::Frame::new().fill(theme::black());
                egui::Panel::top("chrome").exact_size(TITLE_HEIGHT + TABS_HEIGHT).frame(bare).show_separator_line(false).show(ui, |_| {});
                egui::CentralPanel::default().frame(body_frame()).show(ui, |ui| body(ui));
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        fn flatten(shape: &egui::Shape, into: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(inner) => inner.iter().for_each(|shape| flatten(shape, into)),
                shape => into.push(shape.clone()),
            }
        }
        let mut flat = Vec::new();
        for clipped in &shapes {
            flatten(&clipped.shape, &mut flat);
        }
        flat
    }

    #[test]
    fn the_three_mode_segments_on_main_have_room() {
        let snapshot = Snapshot::default();
        for mode in [settings::Mode::Rod, settings::Mode::Harpoon, settings::Mode::Proactive] {
            let settings = Settings { mode, advanced_mode: true, ..Settings::default() };
            let shapes = laid_out(|ui| {
                let view = MainView { snapshot: &snapshot, settings: &settings, preview: None, notice: None };
                main_tab::show(ui, &view);
            });
            let centre = |label: &str| {
                shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some(shape.visual_bounding_rect().center().x),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{label} is drawn in {mode:?}"))
            };
            let (rod, harpoon, proactive) = (centre("Rod fishing"), centre("Harpoon"), centre("Proactive"));
            // The labels sit in the middle of equal segments, so the gap between two centres is a segment's width.
            for width in [harpoon - rod, proactive - harpoon] {
                assert!(width >= 90.0, "{mode:?}: a mode segment is only {width:.1} px wide");
            }
        }
    }

    fn every_section_open(settings: &mut Settings) {
        settings.sections_open = settings::SectionsOpen {
            fishing: true,
            tools: true,
            recharge: true,
            tests: true,
            aquarium: true,
            totem: true,
            alerts: true,
            app: true,
            harpoon: true,
            rod_swap: true,
            rod_profiles: true,
            appraise: true,
        };
    }

    #[test]
    fn every_tab_stays_inside_the_window() {
        let snapshot = Snapshot::default();
        let mut failures = Vec::new();
        let mut check = |name: &str, found: Vec<String>| failures.extend(found.into_iter().map(|line| format!("{name}: {line}")));

        for mode in [settings::Mode::Rod, settings::Mode::Harpoon, settings::Mode::Proactive] {
            // Harpoon mode with a few Shoot first tags, the longest bestiary names among them.
            let shoot_first = ["Scalloped Hammerhead", "Leviathan Humpback Anglerfish", "Andaman Shortnose Chimaera", "Cod"].map(String::from).to_vec();
            let settings = Settings { mode, advanced_mode: true, harpoon_priority_fish: shoot_first, ..Settings::default() };
            check(&format!("Main ({mode:?})"), past_the_right_edge(|ui| {
                let view = MainView { snapshot: &snapshot, settings: &settings, preview: None, notice: Some("Hotkey not set: F5 is taken") };
                main_tab::show(ui, &view);
            }));
        }
        let appraise_snapshot = Snapshot {
            attach: worker::AttachStatus::Attached,
            appraise_status: Some("Appraising stopped by you: 12 tries, 27,800 C$".into()),
            note: Some("Pick a mutation or a rule to stop at in the Appraise tab first".into()),
            ..Snapshot::default()
        };
        let settings = Settings { auto_appraise: true, advanced_mode: true, ..Settings::default() };
        check("Main (Appraise mode)", past_the_right_edge(|ui| {
            let view = MainView { snapshot: &appraise_snapshot, settings: &settings, preview: None, notice: None };
            main_tab::show(ui, &view);
        }));
        let mut settings = Settings::default();
        check("Rod", past_the_right_edge(|ui| {
            rod_tab::show(ui, &mut settings, &snapshot.owned_rods);
        }));
        let mut settings = Settings::default();
        check("Enchant", past_the_right_edge(|ui| {
            enchant_tab::show_with(ui, &mut settings, &snapshot);
        }));
        for running in [true, false] {
            let mut settings = Settings { auto_appraise: running, ..Settings::default() };
            let status = Some("Appraising \u{b7} 12 tries \u{b7} 27,800 C$ spent \u{b7} last: Albino 3.2 kg");
            let view = AppraiseView { running, status, note: Some("Stop the macro before appraising"), hotkey: FunctionKey::F1 };
            check(&format!("Appraise (running {running})"), past_the_right_edge(|ui| {
                appraise_tab::show(ui, &mut settings, view);
            }));
        }
        let log = LogView::default();
        check("Log", past_the_right_edge(|ui| {
            log.show(ui, true, false);
        }));
        let rods = ["Castbound".to_string(), "Noiseform".to_string(), "Trident Rod".to_string()];
        for mode in [settings::Mode::Rod, settings::Mode::Harpoon, settings::Mode::Proactive] {
            for owned in [&rods[..], &[]] {
                let mut settings = Settings { mode, advanced_mode: true, auto_totem: true, rod_swap: true, ..Settings::default() };
                every_section_open(&mut settings);
                settings.dynamic.cast_mode = settings::CastMode::Custom;
                settings.discord_webhook = settings::Secret("not a webhook".into());
                settings.rod_rules.push(settings::RodRule { rod: "Trident Rod".into(), ..Default::default() });
                check(&format!("Settings ({mode:?}, {} rods)", owned.len()), past_the_right_edge(|ui| {
                    settings_tab::show(ui, &mut settings);
                }));
            }
        }
        let mut settings = Settings { advanced_mode: true, ..Settings::default() };
        check("Advanced", past_the_right_edge(|ui| advanced_tab::show(ui, &mut settings)));
        let updater = crate::update::Updater::idle();
        check("About", past_the_right_edge(|ui| {
            about::show(ui, &updater, false);
        }));
        check("Update now", past_the_right_edge(|ui| {
            about::update_ready(ui, "10.10.10", true);
        }));
        assert!(failures.is_empty(), "{} shapes pass the window's right edge:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn the_strip_shows_advanced_only_in_advanced_mode() {
        let names = |advanced| shown_tabs(advanced).into_iter().map(|(_, name)| name).collect::<Vec<_>>();
        assert!(names(false).contains(&"Appraise") && names(false).contains(&"Rod") && !names(false).contains(&"Advanced"));
        assert!(names(true).contains(&"Advanced"));
    }

    #[test]
    fn all_the_tabs_fit_the_window() {
        let mut used = 0.0;
        let room = WINDOW_SIZE[0] - 2.0 * f32::from(SIDE_MARGIN);
        crate::ui::draw_headless(&egui::Context::default(), |ui| {
            let mut tab = Tab::Main;
            let size = egui::Vec2::new(room, TABS_HEIGHT);
            used = ui.allocate_ui(size, |ui| ui.horizontal(|ui| widgets::tabs(ui, &mut tab, &TABS)).response.rect.width()).inner;
        });
        assert!(used > 0.0 && used <= room + 0.5, "the tabs are {used} px wide and have {room} px");
    }

    #[test]
    fn the_tab_switch_eases_out_over_its_duration() {
        assert_eq!(tab_progress(None, 5.0), 1.0);
        assert_eq!(tab_progress(Some(5.0), 5.0), 0.0);
        assert_eq!(tab_progress(Some(5.0), 6.0), 1.0);
        assert_eq!(widgets::ease_out(0.0), 0.0);
        assert_eq!(widgets::ease_out(1.0), 1.0);
        // Ease-out is ahead of linear early on.
        assert!(widgets::ease_out(0.25) > 0.25 && widgets::ease_out(0.5) > 0.5);
    }

    #[test]
    fn the_pin_maps_to_the_window_level() {
        assert_eq!(window_level(true), WindowLevel::AlwaysOnTop);
        assert_eq!(window_level(false), WindowLevel::Normal);
    }
}
