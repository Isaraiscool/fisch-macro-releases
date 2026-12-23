// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

mod about;
mod advanced_tab;
mod app;
mod appraise_tab;
mod choice_picker;
mod enchant_tab;
#[cfg(feature = "dev-tools")]
mod explorer;
mod icons;
#[cfg(feature = "dev-tools")]
mod live;
mod log_tab;
mod main_tab;
mod preview;
mod settings_tab;
mod shoot_first;
mod theme;
mod totem_picker;
mod widgets;
mod rod_icons;
mod rod_tab;

use crate::applog;
use crate::settings::{self, Settings};
use eframe::egui;

/// The width the tabs draw in: the window less its side margins.
/// Opens the main window and returns when it closes. The worker and hotkey threads end with it.
pub fn run_main() -> Result<(), String> {
    let dir = settings::default_dir();
    applog::init(&dir).map_err(|error| error.to_string())?;
    let settings = Settings::load_from(&dir);
    applog::set_debug(settings.debug_mode);
    // A kept update installs now, before the window opens: the installer opens the app again.
    if crate::update::apply_pending(&dir, env!("CARGO_PKG_VERSION")) {
        return Ok(());
    }
    if !crate::win32::is_per_monitor_dpi() {
        log::warn!("Windows display scaling is not handled for this app: clicks may land off on a scaled screen");
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title(about::APP_NAME)
        .with_icon(icons::window_icon())
        .with_inner_size(app::WINDOW_SIZE)
        .with_resizable(false)
        .with_decorations(false)
        .with_window_level(app::window_level(settings.always_on_top));
    // 4x MSAA on top of egui's own feathering, for smoother edges on round icons and curves.
    let options = eframe::NativeOptions { viewport, multisampling: 4, ..Default::default() };
    eframe::run_native(
        about::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::MainApp::new(cc, settings)))),
    )
    .map_err(|error| error.to_string())
}

/// Opens the live reel window on its own and returns when it closes. With a file it plays that demo instead.
#[cfg(feature = "dev-tools")]
pub fn run_live_reel(demo: Option<&std::path::Path>) -> Result<(), String> {
    let (title, app) = match demo {
        Some(path) => (live::DEMO_TITLE, live::LiveApp::demo(path)?),
        None => (live::TITLE, live::LiveApp::default()),
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_icon(icons::window_icon())
        .with_inner_size(live::SIZE)
        .with_active(false)
        .with_always_on_top();
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        title,
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| error.to_string())
}

/// Opens the memory explorer on its own and returns when it closes.
#[cfg(feature = "dev-tools")]
pub fn run_explorer() -> Result<(), String> {
    let viewport = egui::ViewportBuilder::default()
        .with_title(app::EXPLORER_TITLE)
        .with_icon(icons::window_icon())
        .with_inner_size(app::EXPLORER_SIZE)
        .with_decorations(false);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        app::EXPLORER_TITLE,
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(explorer::ExplorerApp::default()))
        }),
    )
    .map_err(|error| error.to_string())
}

/// Lays out one frame with no window, with the app's theme and fonts. For tests that only need the layout to run.
#[cfg(test)]
fn draw_headless(ctx: &egui::Context, add_contents: impl FnMut(&mut egui::Ui)) {
    theme::apply(ctx);
    let mut output = ctx.run_ui(egui::RawInput::default(), add_contents);
    output.textures_delta.clear();
}

/// Lays out one headless frame and returns every text it draws, one per line.
#[cfg(test)]
fn headless_text(add_contents: impl FnMut(&mut egui::Ui)) -> String {
    fn collect(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => into.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, into)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    let mut output = ctx.run_ui(egui::RawInput::default(), add_contents);
    output.textures_delta.clear();
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts.join("\n")
}
