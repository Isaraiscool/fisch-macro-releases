// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use crate::fishing::{FishingGame, PowerRead, ReelState};
use crate::game::{MemoryGame, ReelExtras};
use crate::instance::Game;
use crate::offsets::{self, Choice, Fetch, Origin, OffsetsStatus, SourceOptions, Sources, offsets_line};
use crate::process::{self, Process};
use crate::reel::{BeamSnapshot, Hazard};
use crate::session::{FISCH_UNIVERSE_ID, Session};
use crate::settings::{self, Settings};
use crate::world;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const USAGE: &str = "usage:
  fisch-macro info
  fisch-macro tree <path> [depth]          e.g. tree LocalPlayer.PlayerGui 3
  fisch-macro find <text> [root] [depth]   search names/classes/text, e.g. find Aquarium LocalPlayer.PlayerGui 12
  fisch-macro reel [seconds]               fish, bar, progress, Noiseform state and hazards while the reel GUI is up
  fisch-macro cast [seconds]               cast power while the power bar is up
  fisch-macro rod                          equipped tool, rod name and hotbar state
  fisch-macro shake [seconds]              shake button rectangle while shakeui is up
  fisch-macro world                        weather, time, season, server event and running hunts, read once
  fisch-macro watch [catches]              saves snapshots of the reel GUI and the character to the dumps folder (default 5 catches)
  fisch-macro beams [catches]              logs every change of the reel's Noiseform overlay to dumps/beams.txt (default 5 catches)
  fisch-macro bosswatch [minutes]          records reels whose GUI has parts a normal reel lacks (default 60 min)
  fisch-macro dry [seconds]                the worker with no input: reads everything, logs what it would send (default 60 s)
  fisch-macro live [seconds]               the real macro with no window for a fixed time, then stops (default 60 s)
  fisch-macro poke key <`|1-9|enter>        taps a key in Roblox (focus Roblox first)
  fisch-macro poke click <path>            clicks the centre of a GUI object
  fisch-macro enchant <max rolls> [targets] rolls the held relic like the app's Start enchanting
paths are dotted from the DataModel; shortcuts: LocalPlayer, Character";

/// Interval between live samples.
const REEL_SAMPLE: Duration = Duration::from_millis(100);
const CAST_SAMPLE: Duration = Duration::from_millis(100);
const SHAKE_SAMPLE: Duration = Duration::from_millis(100);
/// Default length of a live check, in seconds.
const LIVE_SECONDS: u64 = 30;

pub fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).unwrap_or("");
    if !matches!(command, "info" | "tree" | "find" | "watch" | "bosswatch" | "beams" | "reel" | "cast" | "rod" | "shake" | "world" | "harpoon" | "appraiseprobe" | "strokewatch" | "poke" | "enchant" | "enchants" | "totemfetch" | "memdump" | "nukewatch" | "fpsprobe" | "strdump" | "searchwatch" | "noiserec" | "finder") {
        println!("{USAGE}");
        return Ok(());
    }
    let game = attach()?;
    match command {
        "info" => info(&game),
        "finder" => finder_check(game),
        "world" => world_report(&game),
        "beams" => beams(&game, args.get(1).and_then(|n| n.parse().ok()).unwrap_or(5)),
        "watch" => watch(&game, args.get(1).and_then(|n| n.parse().ok()).unwrap_or(5)),
        "bosswatch" => boss_watch(&game, args.get(1).and_then(|n| n.parse().ok()).unwrap_or(60)),
        "reel" => {
            live_reel(&mut MemoryGame::new(game), seconds_arg(args));
            Ok(())
        }
        "noiserec" => noise_record(&mut MemoryGame::new(game), args.get(1).and_then(|n| n.parse().ok()).unwrap_or(5)),
        "cast" => {
            live_cast(&mut MemoryGame::new(game), seconds_arg(args));
            Ok(())
        }
        "rod" => {
            rod_report(&mut MemoryGame::new(game));
            Ok(())
        }
        "shake" => {
            live_shake(&mut MemoryGame::new(game), seconds_arg(args));
            Ok(())
        }
        "harpoon" => harpoon(&game),
        "appraiseprobe" => appraise_probe(&game),
        "poke" => poke(&game, &args[1..]),
        "enchant" => enchant_run(game, &args[1..]),
        "totemfetch" => totem_fetch(game, &args[1..].join(" ")),
        "enchants" => {
            use crate::enchant::EnchantGame;
            let mut memory = MemoryGame::new(game);
            println!("equipped rod enchants {:?}", memory.equipped_enchants());
            Ok(())
        }
        "strokewatch" => stroke_watch(&game, args.get(1).and_then(|n| n.parse().ok()).unwrap_or(30)),
        "nukewatch" => {
            // Waits for the nuke minigame, then logs the needle angle (Pointer +0x32C) and the Q/E key states
            // every 2 ms until the needle rests at 0 for 3 s. Read-only.
            #[link(name = "user32")]
            unsafe extern "system" {
                fn GetAsyncKeyState(key: i32) -> i16;
            }
            let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
            let wait: u64 = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(600);
            let path = "LocalPlayer.PlayerGui.NukeMinigame.Center.Marker.Pointer";
            let start = std::time::Instant::now();
            let mut logging: Option<std::time::Instant> = None;
            let mut zero_since: Option<std::time::Instant> = None;
            let mut pointer = None;
            println!("ms,angle,q,e");
            loop {
                if logging.is_none() && start.elapsed().as_secs() > wait {
                    println!("# no minigame");
                    return Ok(());
                }
                if pointer.is_none() {
                    pointer = game.resolve(path);
                }
                let Some(at) = pointer else {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                };
                let angle = game.process.read_f32(at + 0x32C).unwrap_or(f32::NAN);
                let now = std::time::Instant::now();
                if logging.is_none() && angle != 0.0 && angle.is_finite() {
                    logging = Some(now);
                }
                if let Some(t0) = logging {
                    println!("{},{angle:.2},{},{}", now.duration_since(t0).as_millis(), u8::from(down(0x51)), u8::from(down(0x45)));
                    if angle == 0.0 {
                        let since = *zero_since.get_or_insert(now);
                        if now.duration_since(since).as_secs() >= 3 {
                            return Ok(());
                        }
                    } else {
                        zero_since = None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
        "fpsprobe" => fps_probe(&game),
        "searchwatch" => {
            // Read only: the inventory search box's Text and CursorPosition every 200 ms, to check the focus
            // signal by hand (click the box, type, click away).
            let seconds: u64 = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(30);
            let path = args.get(2).map_or("LocalPlayer.PlayerGui.backpack.inventory.Topbar.Search.TextBox", String::as_str);
            let start = Instant::now();
            let mut last = None;
            while start.elapsed().as_secs() < seconds {
                let state = game.resolve(path).map(|textbox| game.textbox_state(textbox));
                if state != last {
                    let focused = state.as_ref().and_then(|s| s.as_ref()).map(|(_, cursor)| *cursor >= 0);
                    println!("{:>6} ms  {state:?}  focused {focused:?}", start.elapsed().as_millis());
                    last = state;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Ok(())
        }
        "strdump" => {
            // Read only: every 8-aligned offset of an instance that holds a readable string, and every i32 of -1,
            // to find a class's own Text, PlaceholderText and CursorPosition offsets.
            let path = args.get(1).map(String::as_str).unwrap_or("");
            let len: usize = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(4096);
            let root = game.resolve(path).ok_or(format!("path not found: {path}"))?;
            for offset in (0..len).step_by(8) {
                let text = game.read_string(root + offset);
                if !text.is_empty() && text.chars().all(|c| !c.is_control()) {
                    println!("{offset:#06x} ({offset}) str {text:?}");
                }
            }
            for offset in (0..len).step_by(4) {
                if game.process.read_i32(root + offset) == Some(-1) {
                    println!("{offset:#06x} ({offset}) i32 -1");
                }
            }
            Ok(())
        }
        "memdump" => {
            // Raw bytes of an instance, as i32 words, to find fields that change.
            let path = args.get(1).map(String::as_str).unwrap_or("");
            let len: usize = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(4096);
            let root = game.resolve(path).ok_or(format!("path not found: {path}"))?;
            let mut bytes = vec![0u8; len];
            game.process.read_bytes(root, &mut bytes);
            for (index, word) in bytes.as_chunks::<4>().0.iter().enumerate() {
                println!("{:#06x} {}", index * 4, i32::from_le_bytes([word[0], word[1], word[2], word[3]]));
            }
            Ok(())
        }
        "tree" => {
            let path = args.get(1).map(String::as_str).unwrap_or("");
            let depth = args.get(2).and_then(|d| d.parse().ok()).unwrap_or(2);
            let root = game.resolve(path).ok_or(format!("path not found: {path}"))?;
            let mut out = String::new();
            tree(&game, root, 0, depth, &mut out);
            print!("{out}");
            Ok(())
        }
        _ => {
            let needle = args.get(1).ok_or("find needs text")?.to_lowercase();
            let path = args.get(2).map(String::as_str).unwrap_or("");
            let depth = args.get(3).and_then(|d| d.parse().ok()).unwrap_or(10);
            let root = game.resolve(path).ok_or(format!("path not found: {path}"))?;
            find(&game, root, &needle, game.name(root), depth);
            Ok(())
        }
    }
}

/// The running Roblox: its process id and the build it runs.
struct Found {
    pid: u32,
    build: String,
}

fn find_roblox() -> Result<Found, String> {
    let pid = process::find_pid(process::ROBLOX_EXE).ok_or("Roblox is not running")?;
    let path = Process::attach(pid)?.image_path()?;
    // As in the app: a folder with no build name gets only the public build's offsets.
    let build = process::version_hash(&path).unwrap_or_else(|| crate::offsets::UNKNOWN_BUILD.to_string());
    Ok(Found { pid, build })
}

/// The offsets sources the user switched on in settings.json.
fn user_source_options() -> SourceOptions {
    let settings = Settings::load_from(&settings::default_dir());
    SourceOptions { custom_url: settings.offsets_custom_url, openmacro: settings.offsets_openmacro, rejected: Vec::new() }
}

/// Attaches for one command: asks the API for the build's offsets, once.
pub fn attach() -> Result<Game, String> {
    let found = find_roblox()?;
    let fetched = offsets::fetch_with(&found.build, &user_source_options());
    attach_with(&found, fetched)
}

/// The result of `attach_sparing`, with the build the API was asked for, if it was asked.
pub struct Attempt {
    pub game: Result<Game, String>,
    pub asked: Option<String>,
}

/// Attaches with the offsets already on this PC when they are for the running build.
/// The API is asked only when they are not, and only when `may_ask` allows it for that build.
pub fn attach_sparing(may_ask: impl FnOnce(&str) -> bool) -> Attempt {
    let found = match find_roblox() {
        Ok(found) => found,
        Err(reason) => return Attempt { game: Err(reason), asked: None },
    };
    let local = attach_with(&found, Fetch::Unreachable("the offsets API was not asked".into()));
    if local.is_ok() {
        return Attempt { game: local, asked: None };
    }
    if !may_ask(&found.build) {
        return Attempt { game: local, asked: None };
    }
    let fetched = offsets::fetch_with(&found.build, &user_source_options());
    Attempt { game: attach_with(&found, fetched), asked: Some(found.build) }
}

/// Opens Roblox with the offsets chosen from `fetched` and the copies on disk, and checks them against the game.
fn attach_with(found: &Found, fetched: Fetch) -> Result<Game, String> {
    let build = found.build.clone();
    let sources = Sources { fetched, saved: offsets::read_saved(), bundled: offsets::bundled() };
    let (table, feed, origin) = match offsets::choose(&build, sources) {
        Choice::Use { offsets, feed, origin } => (offsets, feed, origin),
        Choice::WaitingForBuild => return Err(offsets_line(&OffsetsStatus::WaitingForBuild { build })),
        Choice::Offline(reason) => return Err(format!("{}: {reason}", offsets_line(&OffsetsStatus::Offline { build }))),
    };
    let game = Game { process: Process::attach(found.pid)?, offsets: table };
    game.probe().map_err(|e| format!("offsets don't work for this build: {e}"))?;
    eprintln!("attached pid {}, build {build}, offsets: {}", found.pid, origin.label());
    if origin == Origin::Api && feed_is_proven(&game) {
        offsets::save(&feed).map_err(|e| format!("can't save offsets: {e}"))?;
    }
    Ok(game)
}

/// Whether a downloaded feed may be saved: only in Fisch with the GUI check passed. In a lobby the
/// probe proves the tree offsets and nothing about the GUI ones, so the feed is left unsaved.
fn feed_is_proven(game: &Game) -> bool {
    Session::is_in_fisch(game) && game.probe_gui() == Ok(true)
}

/// Prints the world state once. Read-only. The server's location and the player's name are not read for it.
fn world_report(game: &Game) -> Result<(), String> {
    if !Session::is_in_fisch(game) {
        return Err("join Fisch first: this game has no Fisch world".into());
    }
    let state = world::read(game).ok_or("ReplicatedStorage.world was not found")?;
    println!("{}", state.report());
    println!("{:<24}{}", "Main tab line", state.summary());
    Ok(())
}

fn info(game: &Game) -> Result<(), String> {
    let dm = game.data_model().ok_or("no DataModel")?;
    let game_id = game.data_model_id("GameId").unwrap_or(0);
    println!("DataModel   0x{dm:X}");
    println!("PlaceId     {}", game.data_model_id("PlaceId").unwrap_or(0));
    println!("GameId      {game_id} ({})", if game_id == FISCH_UNIVERSE_ID { "Fisch" } else { "not Fisch" });
    if let Some(p) = game.local_player() {
        println!("LocalPlayer {} (0x{p:X})", game.name(p));
    }
    let mut session = Session::new();
    println!("PlayerGui   {}", address(session.player_gui(game)));
    println!("Character   {}", address(session.character(game)));
    println!("Viewport    {}", game.viewport_size().map_or("unreadable".into(), |(w, h)| format!("{w:.0} x {h:.0}")));
    match session.check(game) {
        Ok(()) => println!("Session     ok"),
        Err(fault) => println!("Session     {fault}"),
    }
    for c in game.children(dm) {
        println!("  {} [{}]", game.name(c), game.class(c));
    }
    Ok(())
}

/// Seconds from the second argument, or the default. Read-only: sampling never sends input.
fn seconds_arg(args: &[String]) -> Duration {
    Duration::from_secs(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(LIVE_SECONDS))
}

/// Calls `tick` with the time since the start, once per `interval`, for `duration`.
fn sample_for(duration: Duration, interval: Duration, mut tick: impl FnMut(Duration)) {
    let start = Instant::now();
    while start.elapsed() < duration {
        tick(start.elapsed());
        std::thread::sleep(interval);
    }
}

/// Records the player's own Noiseform reels: every 10 ms the fish, the bar, the progress, whether the left
/// mouse button is held, the warnings and the strike zones, as CSV in dumps/noise-N.csv. Only reels where a
/// warning showed are kept. Read-only: it never sends input.
fn noise_record(memory: &mut MemoryGame, reels: usize) -> Result<(), String> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    std::fs::create_dir_all("dumps").map_err(|e| e.to_string())?;
    let mut kept = 0;
    println!("recording your next {reels} Noiseform reels...");
    while kept < reels {
        // Wait for a reel.
        while !memory.reel().is_ok_and(|s| s.gui_visible && s.bars.is_some()) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let start = Instant::now();
        let mut csv = String::from("ms,fish,bar,width,progress,mouse,warnings,zones,lasers\n");
        let mut warned = false;
        while let Ok(state) = memory.reel() {
            if !state.gui_visible {
                break;
            }
            let Some(bars) = state.bars.as_ref() else { break };
            let mouse = unsafe { GetAsyncKeyState(0x01) } < 0;
            let (warnings, zones, lasers) = bars.beams.as_ref().map_or((String::new(), String::new(), false), |b| {
                let zones: Vec<String> = b.zones.iter().map(|z| format!("{:.4}+{:.4}", z.x, z.width)).collect();
                (b.warnings.iter().map(u64::to_string).collect::<Vec<_>>().join(" "), zones.join(" "), b.lasers)
            });
            warned |= !warnings.is_empty();
            let _ = writeln!(
                csv,
                "{},{:.4},{:.4},{:.4},{},{},{},{},{}",
                start.elapsed().as_millis(),
                bars.fish,
                bars.bar_center,
                bars.bar_width,
                state.progress_percent.map_or(String::new(), |p| format!("{p:.1}")),
                u8::from(mouse),
                warnings,
                zones,
                u8::from(lasers)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        if warned {
            kept += 1;
            let path = format!("dumps/noise-{kept}.csv");
            std::fs::write(&path, &csv).map_err(|e| e.to_string())?;
            println!("saved {path} ({:.1} s)", start.elapsed().as_secs_f32());
        } else {
            println!("a reel with no warning, not kept");
        }
    }
    println!("done");
    Ok(())
}

fn live_reel(memory: &mut MemoryGame, duration: Duration) {
    sample_for(duration, REEL_SAMPLE, |at| match memory.reel() {
        Ok(state) if state.gui_visible => {
            let extras = memory.reel_extras();
            println!("t={:6.2}s {}", at.as_secs_f32(), reel_line(&state, &extras));
        }
        Ok(_) => {}
        Err(fault) => println!("t={:6.2}s fault: {fault}", at.as_secs_f32()),
    });
}

/// One line of the reel readings. Fields that could not be read show "?".
fn reel_line(state: &ReelState, extras: &ReelExtras) -> String {
    let bars = state.bars.as_ref().map_or_else(
        || "fish/bar not readable".to_string(),
        |bars| format!("fish {:.3} bar {:.3} width {:.3}", bars.fish, bars.bar_center, bars.bar_width),
    );
    let progress = state.progress_percent.map_or("?".to_string(), |p| format!("{p:.1}%"));
    let icon = extras.icon.as_deref().unwrap_or("?");
    let speed = extras.progress_speed.as_deref().unwrap_or("?");
    let beams = state.bars.as_ref().and_then(|bars| bars.beams.as_ref()).map_or(String::new(), |b| format!(" | {}", beam_text(b)));
    let hazards = state.bars.as_ref().map_or(String::new(), |bars| hazard_text(&bars.hazards));
    format!("{bars} | progress {progress} | icon {icon} | speed {speed}{beams}{hazards}")
}

/// The hazards on the bar, each as kind, centre and seconds to impact. Empty when there are none.
fn hazard_text(hazards: &[Hazard]) -> String {
    if hazards.is_empty() {
        return String::new();
    }
    let each = hazards.iter().map(|h| {
        let eta = h.eta.map_or("?".to_string(), |eta| format!("{eta:.2}s"));
        format!("{}@{:.3} in {eta}", h.kind.label(), h.x + h.width / 2.0)
    });
    format!(" | hazards [{}]", each.collect::<Vec<_>>().join(" "))
}

fn beam_text(beams: &BeamSnapshot) -> String {
    let warning = format!("{:?}", beams.warnings);
    let zones: Vec<String> = beams.zones.iter().map(|z| format!("x{:.3}+{:.3}:{}", z.x, z.width, z.symbol)).collect();
    format!("warning {warning} zones [{}] lasers {}", zones.join(" "), beams.lasers)
}

fn live_cast(memory: &mut MemoryGame, duration: Duration) {
    sample_for(duration, CAST_SAMPLE, |at| match memory.power_percent() {
        Ok(PowerRead::Percent(power)) => println!("t={:6.2}s power {power:.1}%", at.as_secs_f32()),
        Ok(PowerRead::Unknown | PowerRead::NoBar) => {}
        Err(fault) => println!("t={:6.2}s fault: {fault}", at.as_secs_f32()),
    });
}

fn live_shake(memory: &mut MemoryGame, duration: Duration) {
    sample_for(duration, SHAKE_SAMPLE, |at| match memory.shake_button() {
        Ok(Some(button)) => {
            let r = button.rect;
            let (vw, vh) = button.viewport;
            println!(
                "t={:6.2}s shake button x {:.1} y {:.1} w {:.1} h {:.1} (viewport {vw:.0} x {vh:.0})",
                at.as_secs_f32(),
                r.x,
                r.y,
                r.w,
                r.h
            );
        }
        Ok(None) => {}
        Err(fault) => println!("t={:6.2}s fault: {fault}", at.as_secs_f32()),
    });
}

fn rod_report(memory: &mut MemoryGame) {
    let tool = memory.equipped_tool_name().unwrap_or_else(|| "none".into());
    let rod = memory.rod_name().unwrap_or_else(|| "none".into());
    println!("equipped tool    {tool}");
    println!("rod name         {rod}");
    println!("tool equipped    {}", known(memory.is_tool_equipped()));
    println!("rod equipped     {}", known(memory.is_rod_equipped()));
    println!("hotbar populated {}", memory.is_hotbar_populated());
    for enchant in memory.rod_enchants(&rod) {
        println!("enchant          {} {:?} {:?}", enchant.name, enchant.color, enchant.affix);
    }
    for (name, value) in memory.rod_stats(&rod) {
        println!("stat             {name}: {value}");
    }
}

/// A yes or no that may not be readable.
fn known(answer: Option<bool>) -> &'static str {
    match answer {
        Some(true) => "true",
        Some(false) => "false",
        None => "unknown (the character could not be read)",
    }
}

fn address(found: Option<usize>) -> String {
    found.map_or("not found".into(), |a| format!("0x{a:X}"))
}

/// Waits for the reel GUI, then saves snapshots of it and the character while it's up.
/// Names a normal or Noiseform reel is made of. Anything else under the reel GUI is recorded.
const KNOWN_REEL_PARTS: &[&str] = &[
    "reel", "bar", "fish", "playerbar", "progress", "progressspeed", "trueprogressspeed", "icon", "beamZone",
    "BeamWarning1", "BeamWarning2", "BeamWarning3", "Laser", "Pattern", "Symbol", "Glow", "Middle", "Spared",
    // Seen on every ordinary reel (2026-12-17): styling, controls, rod art and Noiseform effects.
    "UICorner", "stroke", "UIGradient", "UIAspectRatioConstraint", "Beam", "sparkles", "licon", "ricon",
    "xboxcontrol", "left", "right", "Rod", "Handle", "ApexGradient", "modal", "Shine", "Seraphic", "UIScale",
    "mobile", "text", "UIStroke", "pc", "negativeGradient", "positiveGradient", "PointyCircleStatic",
    "RhythmicOverlay", "dirchangeleft", "dirchangeright", "progressChunk", "topGlow", "UIShadow", "popup",
    "Default", "Frame", "stabbystab", "BeamStar",
    // Falling stars (2026-12-17, dumps/boss_167.txt): read as hazards and dodged by the reel controller.
    "starTemplate", "star", "explode", "ring1", "ring2", "shockwave", "glow", "glow2", "trail", "trail2", "fall",
    "impact",
];
/// How often the boss watcher looks at the reel, and the most snapshots kept per reel.
const BOSS_SAMPLE: Duration = Duration::from_millis(100);
const BOSS_SNAPSHOTS_PER_REEL: usize = 400;

/// Read-only: while the macro fishes, records every reel whose GUI holds parts a normal reel does not have.
fn boss_watch(game: &Game, minutes: u64) -> Result<(), String> {
    let dir = std::path::Path::new("dumps");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let total = Duration::from_secs(minutes * 60);
    let mut reel_count = 0;
    println!("watching reels for unknown parts for {minutes} min...");
    while started.elapsed() < total {
        let Some(reel) = game.resolve("LocalPlayer.PlayerGui.reel") else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        reel_count += 1;
        let reel_started = Instant::now();
        let mut kept = 0;
        let mut seen: Vec<String> = Vec::new();
        let mut out = String::new();
        let mut shown_at_start: Option<Vec<String>> = None;
        let mut appeared: Vec<String> = Vec::new();
        while game.resolve("LocalPlayer.PlayerGui.reel") == Some(reel) && started.elapsed() < total {
            let mut names = Vec::new();
            part_names(game, reel, 0, &mut names);
            let unknown: Vec<String> =
                names.into_iter().filter(|name| !KNOWN_REEL_PARTS.contains(&name.as_str())).collect();
            let mut shown = Vec::new();
            shown_paths(game, reel, "", 0, &mut shown);
            match &shown_at_start {
                None => shown_at_start = Some(shown),
                Some(start) => {
                    for path in shown.iter().filter(|path| !start.contains(path)) {
                        if !appeared.iter().any(|seen| seen.starts_with(&format!("{path} @"))) {
                            appeared.push(format!("{path} @{:.2}s", reel_started.elapsed().as_secs_f64()));
                        }
                    }
                }
            }
            for name in &unknown {
                if !seen.contains(name) {
                    println!("reel {reel_count} t={:.2}s new part: {name}", reel_started.elapsed().as_secs_f64());
                    seen.push(name.clone());
                }
            }
            if !unknown.is_empty() && kept < BOSS_SNAPSHOTS_PER_REEL {
                out.push_str(&format!("==== t={:.3}s\n", reel_started.elapsed().as_secs_f64()));
                tree(game, reel, 0, 8, &mut out);
                kept += 1;
            }
            std::thread::sleep(BOSS_SAMPLE);
        }
        let mut lines = format!("reel {reel_count} ({:.1} s):", reel_started.elapsed().as_secs_f64());
        for entry in &appeared {
            let _ = write!(lines, " {entry};");
        }
        lines.push('\n');
        append(&dir.join("visibility.txt"), &lines)?;
        if kept > 0 {
            let file = dir.join(format!("boss_{reel_count:03}.txt"));
            std::fs::write(&file, &out).map_err(|e| e.to_string())?;
            println!("reel {reel_count}: {kept} snapshots with {} unknown parts -> {}", seen.len(), file.display());
        }
    }
    println!("done: {reel_count} reels watched");
    Ok(())
}

/// Dotted paths of the visible GUI objects under `node`.
fn shown_paths(game: &Game, node: usize, prefix: &str, level: usize, out: &mut Vec<String>) {
    if level > 8 {
        return;
    }
    for child in game.children(node) {
        let path = format!("{prefix}{}", game.name(child));
        if game.visible(child) == Some(false) {
            continue;
        }
        if game.visible(child) == Some(true) {
            out.push(path.clone());
        }
        shown_paths(game, child, &format!("{path}."), level + 1, out);
    }
}

fn append(file: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    let mut handle = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(|e| e.to_string())?;
    handle.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

fn part_names(game: &Game, node: usize, level: usize, out: &mut Vec<String>) {
    if level > 8 {
        return;
    }
    for child in game.children(node) {
        out.push(game.name(child));
        part_names(game, child, level + 1, out);
    }
}

fn watch(game: &Game, catches: usize) -> Result<(), String> {
    let dir = std::path::Path::new("dumps");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    println!("watching for the reel GUI ({catches} catches)...");
    for catch in 1..=catches {
        let reel = loop {
            if let Some(r) = game.resolve("LocalPlayer.PlayerGui.reel") {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        println!("catch {catch}: reel GUI up, snapshotting");
        let mut snap = 0;
        while game.resolve("LocalPlayer.PlayerGui.reel") == Some(reel) && snap < 40 {
            let mut out = String::new();
            tree(game, reel, 0, 8, &mut out);
            if snap == 0
                && let Some(character) = game.resolve("Character")
            {
                out.push_str("\n==== Character\n");
                tree(game, character, 0, 4, &mut out);
            }
            let file = dir.join(format!("reel_{catch}_{snap:02}.txt"));
            std::fs::write(&file, out).map_err(|e| e.to_string())?;
            snap += 1;
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        println!("catch {catch}: reel GUI gone after {snap} snapshots");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        if let Some(character) = game.resolve("Character") {
            let mut out = String::new();
            tree(game, character, 0, 5, &mut out);
            let _ = std::fs::write(dir.join(format!("after_catch_{catch}.txt")), out);
        }
    }
    println!("done");
    Ok(())
}

/// Fast poll (~60 Hz) of the reel's overlay: logs every change with the fish and bar positions.
fn beams(game: &Game, catches: usize) -> Result<(), String> {
    std::fs::create_dir_all("dumps").map_err(|e| e.to_string())?;
    let mut log = String::new();
    println!("watching beams for {catches} catches...");
    for catch in 1..=catches {
        let reel = loop {
            if let Some(r) = game.resolve("LocalPlayer.PlayerGui.reel") {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        };
        let start = std::time::Instant::now();
        let _ = writeln!(log, "== catch {catch}");
        let mut last = String::new();
        while game.resolve("LocalPlayer.PlayerGui.reel") == Some(reel) {
            let mut overlay = String::new();
            if let Some(o) = game.child_named(reel, "RhythmicOverlay") {
                for c in game.children(o) {
                    flat(game, c, 3, "overlay", &mut overlay);
                }
            }
            const KNOWN: [&str; 13] = ["fish", "playerbar", "progress", "licon", "ricon", "modal", "mobile", "pc", "progressspeed", "trueprogressspeed", "Glow", "PointyCircleStatic", "Shine"];
            if let Some(bar) = game.child_named(reel, "bar") {
                for c in game.children(bar) {
                    let name = game.name(c);
                    let class = game.class(c);
                    if !KNOWN.contains(&name.as_str()) && !class.starts_with("UI") {
                        flat(game, c, 3, "bar", &mut overlay);
                    }
                }
            }
            for c in game.children(reel) {
                if game.name(c).starts_with("BeamWarning") {
                    flat(game, c, 1, "reel", &mut overlay);
                }
            }
            if let Some(s) = game.child_named(reel, "Spared") {
                let _ = write!(overlay, "{} | ", line(game, s));
            }
            if overlay != last {
                let bar = game.child_named(reel, "bar");
                let pos = |n: &str| bar.and_then(|b| game.child_named(b, n)).map(|x| line(game, x)).unwrap_or_default();
                let entry = format!("t={:.3}s overlay: {overlay}\n   fish: {}\n   playerbar: {}\n", start.elapsed().as_secs_f32(), pos("fish"), pos("playerbar"));
                print!("{entry}");
                log.push_str(&entry);
                last = overlay;
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        std::fs::write("dumps/beams.txt", &log).map_err(|e| e.to_string())?;
    }
    println!("done");
    Ok(())
}

/// Appends a node and its non-UI descendants as "prefix.name [...] | " entries.
fn flat(game: &Game, node: usize, depth: usize, prefix: &str, out: &mut String) {
    if game.class(node).starts_with("UI") {
        return;
    }
    let path = format!("{prefix}.{}", game.name(node));
    let _ = write!(out, "{path} {} | ", line(game, node).split_once(' ').map_or("", |(_, rest)| rest));
    if depth > 0 {
        for c in game.children(node) {
            flat(game, c, depth - 1, &path, out);
        }
    }
}

fn line(game: &Game, node: usize) -> String {
    let class = game.class(node);
    let details = game.details(node, &class);
    let mut s = format!("{} [{}]", game.name(node), class);
    if !details.is_empty() {
        let _ = write!(s, "  {details}");
    }
    s
}

fn tree(game: &Game, node: usize, level: usize, max: usize, out: &mut String) {
    let _ = writeln!(out, "{}{}", "  ".repeat(level), line(game, node));
    if level >= max {
        let n = game.children(node).len();
        if n > 0 {
            let _ = writeln!(out, "{}  ... {n} children", "  ".repeat(level));
        }
        return;
    }
    for child in game.children(node) {
        tree(game, child, level + 1, max, out);
    }
}

/// Searches below `root` for `needle` (lower case) in names, classes, texts and values. The top branches are
/// shared out to one thread each, every thread with its own handle; a class name is read once per class; and the
/// full line (visibility, rect) is read only for a hit.
fn find(game: &Game, root: usize, needle: &str, path: String, depth: usize) {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let mut buckets = vec![Vec::new(); threads];
    for (index, top) in game.children(root).into_iter().enumerate() {
        buckets[index % threads].push(top);
    }
    let started = Instant::now();
    let workers: Vec<_> = buckets
        .into_iter()
        .filter(|bucket| !bucket.is_empty())
        .map(|bucket| {
            let (pid, offsets, needle, path) = (game.process.pid, game.offsets.clone(), needle.to_string(), path.clone());
            std::thread::spawn(move || {
                let process = match Process::attach(pid) {
                    Ok(process) => process,
                    Err(error) => {
                        eprintln!("a search thread could not attach: {error}");
                        return (Vec::new(), 0);
                    }
                };
                let game = Game { process, offsets };
                let mut search = Search { game: &game, needle: &needle, classes: std::collections::HashMap::new(), hits: Vec::new(), visited: 0 };
                for top in bucket {
                    search.walk(top, &path, depth);
                }
                (search.hits, search.visited)
            })
        })
        .collect();
    let mut visited = 0;
    for worker in workers {
        let (hits, count) = worker.join().unwrap_or_default();
        visited += count;
        hits.iter().for_each(|hit| println!("{hit}"));
    }
    eprintln!("searched {visited} instances in {} ms", started.elapsed().as_millis());
}

struct Search<'a> {
    game: &'a Game,
    needle: &'a str,
    classes: std::collections::HashMap<usize, String>,
    hits: Vec<String>,
    visited: usize,
}

impl Search<'_> {
    fn class(&mut self, node: usize) -> String {
        match self.game.class_descriptor(node) {
            Some(descriptor) => self.classes.entry(descriptor).or_insert_with(|| self.game.class_name_of(descriptor)).clone(),
            None => self.game.class(node),
        }
    }

    fn walk(&mut self, node: usize, parent: &str, depth: usize) {
        self.visited += 1;
        let name = self.game.name(node);
        let class = self.class(node);
        let path = format!("{parent}.{name}");
        let named = name.to_lowercase().contains(self.needle) || class.to_lowercase().contains(self.needle);
        // Only texts, images and values can hold the needle in their details.
        let has_text = class.contains("Text") || class.contains("Image") || class.ends_with("Value");
        let details = if named || has_text { self.game.details(node, &class) } else { String::new() };
        if named || details.to_lowercase().contains(self.needle) {
            let tail = if details.is_empty() { String::new() } else { format!("  {details}") };
            self.hits.push(format!("{path}  ->  {name} [{class}]{tail}"));
        }
        if depth > 0 {
            for child in self.game.children(node) {
                self.walk(child, &path, depth - 1);
            }
        }
    }
}


/// Every roaming fish with its rarity, hitbox position and where it lands on screen (viewport pixels).
fn harpoon(game: &Game) -> Result<(), String> {
    let root = game.resolve("Workspace.active.roamingFish").ok_or("no roamingFish folder")?;
    let matrix = game.view_matrix().ok_or("view matrix not readable")?;
    let (width, height) = game.viewport_size().ok_or("viewport not readable")?;
    println!("viewport {width} x {height}");
    let project = |point: [f32; 3]| crate::harpoon::project::project(&matrix, point, (width, height));
    if let Some(root_part) = game.resolve("Character.HumanoidRootPart").and_then(|part| game.part_position(part)) {
        println!("character at {root_part:?} -> {:?}", project(root_part));
    }
    for rarity in game.children(root) {
        for fish in game.children(rarity) {
            let Some(hitbox) = game.child_named(fish, "Hitbox") else { continue };
            let Some([x, y, z]) = game.part_position(hitbox) else { continue };
            let screen = project([x, y, z]);
            let at = screen.map_or("behind camera".to_string(), |(sx, sy)| format!("screen ({sx:.0}, {sy:.0})"));
            println!("{:<10} {:<28} pos=({x:.1},{y:.1},{z:.1})  {at}", game.name(rarity), game.name(fish));
        }
    }
    Ok(())
}

/// Read only: where the Appraiser's options billboard and the heads around it land on screen, for calibrating
/// auto appraise's clicks.
fn appraise_probe(game: &Game) -> Result<(), String> {
    let matrix = game.view_matrix().ok_or("view matrix not readable")?;
    let (width, height) = game.viewport_size().ok_or("viewport not readable")?;
    println!("viewport {width} x {height}");
    println!("matrix {matrix:?}");
    let project = |point: [f32; 3]| crate::harpoon::project::project(&matrix, point, (width, height));
    for path in ["Character.Head", "Character.HumanoidRootPart", "Workspace.world.npcs.Appraiser.Head", "Workspace.world.npcs.Appraiser.HumanoidRootPart"] {
        if let Some(position) = game.resolve(path).and_then(|part| game.part_position(part)) {
            println!("{path} {position:?} -> {:?}", project(position));
        }
    }
    if let Some(link) = game.resolve("Character.dialoglink") {
        let target = game.process.read_ptr(link.wrapping_add(game.offsets.get("Value").copied().unwrap_or(0)));
        if target != 0 {
            println!("dialoglink -> {} [{}] parent {}", game.name(target), game.class(target), game.parent(target).map(|p| game.name(p)).unwrap_or_default());
        }
    }
    if let Some(options) = game.resolve("LocalPlayer.PlayerGui.options") {
        // The BillboardGui's own bytes as floats, to spot Size, StudsOffset and the like.
        let mut bytes = vec![0u8; 0x800];
        game.process.read_bytes(options, &mut bytes);
        for (index, word) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let float = f32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            let pointer = index % 2 == 0 && index * 4 + 8 <= bytes.len() && {
                let value = u64::from_le_bytes(bytes[index * 4..index * 4 + 8].try_into().unwrap_or([0; 8]));
                (0x10000..0x7FFF_FFFF_FFFF).contains(&value) && value > 0xFFFF_FFFF
            };
            if pointer {
                let value = u64::from_le_bytes(bytes[index * 4..index * 4 + 8].try_into().unwrap_or([0; 8])) as usize;
                let class = game.class(value);
                if class != "<unknown>" && !class.is_empty() && class.len() < 40 {
                    println!("{:#06x} ptr -> {} [{class}]", index * 4, game.name(value));
                }
            } else if float.is_finite() && float.abs() > 0.001 && float.abs() < 5000.0 {
                println!("{:#06x} f32 {float}", index * 4);
            }
        }
        if let Some(safezone) = game.child_named(options, "safezone") {
            println!("safezone {:?}", game.abs_rect(safezone));
        }
    }
    // What auto appraise reads: the speech line, and each option with the viewport point it would click.
    use crate::appraise::AppraiseGame;
    let mut memory = MemoryGame::new(attach()?);
    println!("speech {:?}", memory.speech());
    println!("distance to the Appraiser {:?}", memory.appraiser_distance());
    println!("held {:?}", memory.held_fish());
    for option in memory.options() {
        let point = option.rect.map(|rect| (rect.x + (rect.w * 0.2).min(180.0), rect.y + rect.h / 2.0));
        println!("option {:?} rect {:?} click at {point:?}", option.text, option.rect);
    }
    Ok(())
}

/// Runs auto enchant on its own, as the app's Start enchanting does.
fn enchant_run(game: Game, args: &[String]) -> Result<(), String> {
    use crate::window::RobloxWindow;
    let max_rolls = args.first().and_then(|n| n.parse().ok()).ok_or("enchant needs the most rolls")?;
    let goal = crate::enchant::Goal { targets: crate::enchant::parse_targets(&args[1..].join(" ")), max_rolls };
    let pid = process::find_pid(process::ROBLOX_EXE).ok_or("Roblox is not running")?;
    let window = RobloxWindow::for_pid(pid);
    let mut memory = MemoryGame::new(game);
    let mut input = crate::input::SendInputSink;
    let mut task = crate::enchant::Task::new(goal);
    loop {
        let mut ports = crate::enchant::Ports { game: &mut memory, window: &window, input: &mut input };
        if let crate::enchant::Progress::Done(outcome) = task.update(Instant::now(), &mut ports) {
            println!("{outcome:?}");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Runs a totem run up to the point the totem is in the hand with the inventory closed, then takes the rod back
/// without using the totem.
fn totem_fetch(game: Game, name: &str) -> Result<(), String> {
    use crate::input::InputSink;
    use crate::window::RobloxWindow;
    let pid = process::find_pid(process::ROBLOX_EXE).ok_or("Roblox is not running")?;
    let window = RobloxWindow::for_pid(pid);
    let mut memory = MemoryGame::new(game);
    let mut input = crate::input::SendInputSink;
    let mut task = crate::totem::Task::new(name);
    let start = Instant::now();
    loop {
        if task.ready_to_use() {
            println!("the {name} is in the hand and the inventory is closed after {:?}", start.elapsed());
            input.tap_key(crate::input::Key::Digit1).map_err(|e| e.to_string())?;
            return Ok(());
        }
        let mut ports = crate::totem::Ports { game: &mut memory, window: &window, input: &mut input };
        let progress = task.update(Instant::now(), &mut ports);
        if progress != crate::totem::Progress::Running {
            println!("{progress:?}");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Taps a key or clicks a GUI object, to explore a screen by hand.
fn poke(game: &Game, args: &[String]) -> Result<(), String> {
    use crate::input::{InputSink, Key, SendInputSink};
    use crate::window::{GameWindow, RobloxWindow};
    let mut sink = SendInputSink;
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("key"), Some(name)) => {
            let key = match name {
                "`" | "backquote" => Key::Backquote,
                "enter" => Key::Enter,
                "g" => Key::G,
                "backspace" => Key::Backspace,
                digit => digit.parse().ok().and_then(Key::digit).ok_or(format!("unknown key {digit}"))?,
            };
            sink.tap_key(key).map_err(|error| format!("{error:?}"))
        }
        (Some("type"), Some(_)) => crate::input::type_text(&args[1..].join(" ")).map_err(|error| format!("{error:?}")),
        (Some("click"), Some(path)) => {
            // "click @x,y" clicks a GUI point; otherwise the centre of the object at `path`.
            let rect = if let Some((x, y)) = path.strip_prefix('@').and_then(|xy| xy.split_once(',')) {
                let (x, y) = (x.parse::<f32>().map_err(|_| "bad x")?, y.parse::<f32>().map_err(|_| "bad y")?);
                crate::instance::Rect { x, y, w: 0.0, h: 0.0 }
            } else {
                let target = game.resolve(path).ok_or(format!("path not found: {path}"))?;
                game.abs_rect(target).ok_or("no GUI rectangle")?
            };
            let viewport = game.viewport_size().ok_or("viewport not readable")?;
            let pid = process::find_pid(process::ROBLOX_EXE).ok_or("Roblox is not running")?;
            let client = RobloxWindow::for_pid(pid).client_rect().ok_or("no Roblox window")?;
            let point = crate::coords::gui_to_screen((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0), client, viewport).ok_or("off screen")?;
            println!("clicking {path} at {point:?}");
            sink.move_cursor(point).map_err(|error| format!("{error:?}"))?;
            std::thread::sleep(Duration::from_millis(120));
            sink.move_cursor(crate::coords::ScreenPoint { x: point.x + 1, y: point.y }).map_err(|error| format!("{error:?}"))?;
            std::thread::sleep(Duration::from_millis(120));
            sink.mouse_left_down().map_err(|error| format!("{error:?}"))?;
            std::thread::sleep(Duration::from_millis(60));
            sink.mouse_left_up().map_err(|error| format!("{error:?}"))
        }
        _ => Err("usage: poke key <key> | poke click <path>".into()),
    }
}

/// Watches the visible PULL button's hoverStroke for `seconds`: prints every 4-byte word of its first 0x400 bytes
/// that changes while one button stays, with the time, so the field that flips when the ring turns blue shows up.
fn stroke_watch(game: &Game, seconds: u64) -> Result<(), String> {
    const LEN: usize = 0x400;
    let started = std::time::Instant::now();
    let mut last: Option<(usize, Vec<u8>)> = None;
    while started.elapsed().as_secs() < seconds {
        let zone = game.resolve("LocalPlayer.PlayerGui.harpoonMinigame.safezone");
        let button = zone.and_then(|zone| {
            game.children(zone).into_iter().rev().find(|&child| game.name(child) == "pull" && game.visible(child) == Some(true))
        });
        let stroke = button.and_then(|button| game.child_named(button, "hoverStroke"));
        match stroke {
            Some(stroke) => {
                let mut bytes = vec![0u8; LEN];
                if game.process.read_bytes(stroke, &mut bytes) {
                    let ms = started.elapsed().as_millis();
                    match &last {
                        Some((seen, old)) if *seen == stroke => {
                            for at in (0..LEN).step_by(4) {
                                if old[at..at + 4] != bytes[at..at + 4] {
                                    let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                                    let float = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                                    println!("{ms:>6} ms  +0x{at:03x}  {:08x} -> {:08x}  ({} -> {})", word(&old[at..]), word(&bytes[at..]), float(&old[at..]), float(&bytes[at..]));
                                }
                            }
                        }
                        _ => println!("{ms:>6} ms  new button"),
                    }
                    last = Some((stroke, bytes));
                }
            }
            None => last = None,
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    Ok(())
}

/// Hides the two offsets that move with every build, lets the finder look for them and compares. Read-only.
fn finder_check(mut game: Game) -> Result<(), String> {
    let known = game.offsets.clone();
    let started = Instant::now();
    let found = crate::finder::find(&mut game);
    println!("took {:.1} s", started.elapsed().as_secs_f32());
    let found = found?;
    for (key, at) in [("FakeDataModelPointer", Some(found.data_model)), ("VisualEnginePointer", Some(found.engine))] {
        println!("{key}: found {:x?}, known {:x?}, same: {}", at, known.get(key), at == known.get(key).copied());
    }
    println!("all DataModel places: {:x?}", found.choices);
    println!("probe: {:?}, viewport: {:?}", game.probe(), game.viewport_size());
    Ok(())
}

/// Read-only search for a value that moves once per rendered frame: scans Workspace, the DataModel and the
/// VisualEngine for f64 clocks that advance with wall time and integers that count up, then samples each
/// candidate as fast as it can for one second and prints how often it changed.
fn fps_probe(game: &Game) -> Result<(), String> {
    const LEN: usize = 0x2000;
    let visual = game.offsets.get("VisualEnginePointer").map(|&o| game.process.read_ptr(game.process.base + o)).unwrap_or(0);
    let regions = [("Workspace", game.resolve("Workspace").unwrap_or(0)), ("DataModel", game.data_model().unwrap_or(0)), ("VisualEngine", visual)];
    for (name, base) in regions {
        if base == 0 {
            println!("# {name}: not found");
            continue;
        }
        let snap = |out: &mut Vec<u8>| {
            out.resize(LEN, 0);
            for (i, chunk) in out.chunks_mut(0x100).enumerate() {
                if !game.process.read_bytes(base + i * 0x100, chunk) {
                    chunk.fill(0);
                }
            }
        };
        let (mut a, mut b) = (Vec::new(), Vec::new());
        snap(&mut a);
        let t0 = Instant::now();
        std::thread::sleep(Duration::from_millis(500));
        snap(&mut b);
        let dt = t0.elapsed().as_secs_f64();
        let mut candidates = Vec::new();
        for off in (0..LEN).step_by(4) {
            if off % 8 == 0 && off + 8 <= LEN {
                let x = f64::from_le_bytes(a[off..off + 8].try_into().unwrap_or_default());
                let y = f64::from_le_bytes(b[off..off + 8].try_into().unwrap_or_default());
                if x.is_finite() && y.is_finite() && x > 0.0 && x < 1e9 && ((y - x) / dt - 1.0).abs() < 0.2 {
                    candidates.push((off, 8, format!("f64 clock {x:.3}->{y:.3}")));
                }
            }
            let x = u32::from_le_bytes(a[off..off + 4].try_into().unwrap_or_default());
            let y = u32::from_le_bytes(b[off..off + 4].try_into().unwrap_or_default());
            let rate = f64::from(y.wrapping_sub(x)) / dt;
            if y > x && (5.0..2000.0).contains(&rate) {
                candidates.push((off, 4, format!("u32 counter {x}->{y} ({rate:.0}/s)")));
            }
            let fx = f32::from_le_bytes(a[off..off + 4].try_into().unwrap_or_default());
            if fx.is_finite() && (0.0005..0.25).contains(&fx) {
                let fy = f32::from_le_bytes(b[off..off + 4].try_into().unwrap_or_default());
                if fy != fx && (0.0005..0.25).contains(&fy) {
                    candidates.push((off, 4, format!("f32 frame-time? {fx:.5}->{fy:.5} ({:.0} / {:.0} fps)", 1.0 / fx, 1.0 / fy)));
                }
            }
        }
        println!("# {name} @ {base:#x}: {} candidates", candidates.len());
        for (off, size, what) in candidates.into_iter().take(40) {
            let start = Instant::now();
            let mut last = [0u8; 8];
            let mut changes = 0u32;
            let mut reads = 0u32;
            while start.elapsed() < Duration::from_secs(1) {
                let mut now = [0u8; 8];
                if game.process.read_bytes(base + off, &mut now[..size]) {
                    reads += 1;
                    if now != last {
                        changes += 1;
                        last = now;
                    }
                }
            }
            println!("{name}+{off:#06x} {what}: {changes} changes/s ({reads} reads)");
        }
    }
    // The performance helper's own readers, for 6 s: the FPS estimator on VisualEngine+0x10/+0x28, the CPU layout
    // and Roblox's busiest threads (query-only handles).
    use crate::perf::{fps, sys, threads};
    println!("# CPU layout: {:?}", sys::cpu_layout());
    let mut estimator = fps::FpsEstimator::default();
    let mut sampler = threads::CpuSampler::default();
    let mut windows = sys::Windows;
    let start = Instant::now();
    let _ = sampler.sample(&mut windows, game.process.pid, 0.0);
    for _ in 0..24 {
        std::thread::sleep(Duration::from_millis(250));
        let at = start.elapsed().as_secs_f64();
        let mut bytes = [0u8; 0x20];
        let sample = (visual != 0 && game.process.read_bytes(visual + fps::FRAME_COUNTER, &mut bytes)).then(|| fps::decode(&bytes, at));
        println!("{at:.2}s {sample:?} -> {:?}", estimator.push(sample));
    }
    let busy = sampler.sample(&mut windows, game.process.pid, start.elapsed().as_secs_f64()).unwrap_or_default();
    println!("# busiest threads: {}", threads::busy_line(&busy));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakegame::Tree;

    #[test]
    fn a_downloaded_feed_is_saved_only_in_fisch_with_a_readable_gui() {
        let mut joined = Tree::fisch();
        joined.add(joined.player_gui, "ScreenGui", "hud");
        assert!(feed_is_proven(&joined.bake().0));
        let mut lobby = Tree::fisch();
        lobby.add(lobby.player_gui, "ScreenGui", "hud");
        lobby.game_id = FISCH_UNIVERSE_ID + 1;
        let lobby = lobby.bake().0;
        assert_eq!(lobby.probe(), Ok(()));
        assert!(!feed_is_proven(&lobby));
        let loading = Tree::fisch().bake().0;
        assert_eq!(loading.probe(), Ok(()));
        assert!(!feed_is_proven(&loading));
    }
}
