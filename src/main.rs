// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

// Release builds have no console window of their own. CLI commands join the calling terminal's console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod applog;
mod appraise;
mod aquarium;
mod bugcode;
mod catchinfo;
mod catchlog;
mod chores;
#[cfg(feature = "dev-tools")]
mod cli;
mod coords;
mod discord;
mod enchant;
mod error;
mod explorer;
#[cfg(test)]
mod fakegame;
mod finder;
mod fishing;
mod fishnames;
mod game;
mod hotkey;
mod input;
mod instance;
mod invsearch;
mod nuke;
mod offsets;
mod pace;
mod perf;
mod process;
mod rod;
mod recharge;
mod reel;
mod reeltrace;
mod robloxlog;
mod rodswap;
mod session;
mod settings;
mod harpoon;
mod stats;
mod totem;
mod update;
mod ui;
mod win32;
mod window;
mod worker;
mod world;

fn main() {
    // The exe manifest already asks for per-monitor DPI, so this call then fails; it covers a build without it.
    win32::enable_per_monitor_dpi();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        None => ui::run_main(),
        #[cfg(feature = "dev-tools")]
        Some("explorer") => ui::run_explorer(),
        #[cfg(feature = "dev-tools")]
        Some("livereel") => ui::run_live_reel(args.get(1).map(std::path::Path::new)),
        Some(command) => {
            win32::attach_parent_console();
            match command {
                #[cfg(feature = "dev-tools")]
                "dry" => worker::dry_run(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60)),
                #[cfg(feature = "dev-tools")]
                "live" => worker::live_run(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60)),
                #[cfg(feature = "dev-tools")]
                _ => cli::run(&args),
                #[cfg(not(feature = "dev-tools"))]
                _ => Err(format!("unknown command: {command}")),
            }
        }
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
