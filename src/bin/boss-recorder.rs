// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Records a boss fight in Fisch, so its attacks can be learned: every piece on the reel bar, when it shows,
//! moves and goes, the fight's sounds, and when the left mouse button is down.
//!
//! It only reads. It has no macro in it, sends no input and changes nothing in the game. The only thing it asks
//! the internet for is the memory offsets of the running Roblox build. Texts are written down only for the reel
//! and the boss bar, with the player's own name taken out.

#[allow(dead_code)]
#[path = "../finder.rs"]
mod finder;
#[allow(dead_code)]
#[path = "../instance.rs"]
mod instance;
#[allow(dead_code)]
#[path = "../offsets.rs"]
mod offsets;
#[allow(dead_code)]
#[path = "../process.rs"]
mod process;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use instance::Game;
use offsets::{Choice, SourceOptions, Sources};
use process::Process;

/// The shortest time between two looks at the game.
const FRAME: Duration = Duration::from_millis(8);
/// How often new screens, the boss bar and the list of sounds are looked for.
const LOOK_AROUND: Duration = Duration::from_millis(100);
/// How long after the last piece is gone a recording goes on.
const LINGER: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(10);
const MAX_DEPTH: usize = 9;
/// A new screen can be big. No more pieces than this are read per look.
const MAX_PIECES: usize = 1500;
/// Smaller moves, in pixels or degrees, are not written down.
const MOVED: f32 = 0.5;
const FOLDER: &str = "boss-recordings";
const PASSIVES: &str = "ReplicatedStorage.shared.modules.LocalPassive";
const FIGHT_MODULE: &str = "GodFight";
/// Screens that come and go in ordinary fishing.
const ORDINARY_SCREENS: [&str; 2] = ["reel", "shakeui"];
const LEFT_BUTTON: i32 = 0x01;
/// Where a GUI piece keeps its rotation (as in game.rs) and the rotation it is drawn with. Checked 2026-12-21.
const ROTATION: usize = 0x32C;
const DRAWN_ROTATION: usize = 0xD0;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

#[derive(Clone, PartialEq)]
struct Piece {
    path: String,
    class: String,
    /// x, y, width, height and rotation.
    place: [f32; 5],
    visible: bool,
    text: String,
}

/// A part of the GUI to record, and whether its texts are written down.
struct Root {
    at: usize,
    texts: bool,
}

fn main() {
    println!("Boss recorder for Fisch. It only reads the game: no macro, no clicks, no keys.");
    println!("Leave this window open and fight the boss by hand. Every reel and fight is kept.\n");
    let folder = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).unwrap_or_default().join(FOLDER);
    if let Err(error) = std::fs::create_dir_all(&folder) {
        println!("Can't make the folder {FOLDER}: {error}");
        wait_for_enter();
        return;
    }
    let mut count = 0;
    loop {
        let (game, exe) = attach();
        println!("Ready. Waiting for a boss fight...");
        watch(&game, exe, &folder, &mut count);
        println!("Roblox closed. Waiting for it to open again...");
    }
}

fn wait_for_enter() {
    println!("Press Enter to close.");
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Waits for Roblox and working offsets. Says once per kind of trouble what it waits for.
fn attach() -> (Game, &'static str) {
    let mut said = String::new();
    loop {
        match try_attach() {
            Ok(found) => return found,
            Err(why) if why != said => {
                println!("{why}");
                said = why;
            }
            Err(_) => {}
        }
        sleep(if said.starts_with("Open Roblox") { Duration::from_secs(1) } else { RETRY });
    }
}

fn try_attach() -> Result<(Game, &'static str), String> {
    let (pid, exe) = process::find_roblox().ok_or("Open Roblox and join Fisch.")?;
    let process = Process::attach(pid)?;
    let build = process.image_path().ok().and_then(|path| process::version_hash(&path)).unwrap_or_else(|| offsets::UNKNOWN_BUILD.into());
    let options = SourceOptions { openmacro: true, ..SourceOptions::default() };
    let sources = Sources { fetched: offsets::fetch_with(&build, &options), saved: offsets::read_saved(), bundled: serde_json::Value::Null };
    let table = match offsets::choose(&build, sources) {
        Choice::Use { offsets, .. } => offsets,
        // Any other build's layout will do for the finder.
        Choice::WaitingForBuild | Choice::Offline(_) => {
            let saved = offsets::read_saved().and_then(|feed| offsets::flatten(&feed).ok());
            saved.ok_or(format!("No offsets for Roblox {build} yet. Trying again..."))?
        }
    };
    let mut game = Game { process, offsets: table };
    if game.probe().is_err() {
        finder::find(&mut game).map_err(|why| format!("Waiting for Fisch to load ({why})..."))?;
        println!("Found the offsets for Roblox {build} in the game itself.");
    }
    Ok((game, exe))
}

fn watch(game: &Game, exe: &str, folder: &Path, count: &mut u32) {
    let mut usual: Option<HashSet<String>> = None;
    while process::is_running(exe, game.process.pid) {
        let Some(gui) = game.resolve("LocalPlayer.PlayerGui") else {
            sleep(Duration::from_secs(1));
            continue;
        };
        let usual = usual.get_or_insert_with(|| open_screens(game, gui).into_iter().map(|(name, _)| name).collect());
        let sounds = fight_sounds(game);
        let started = Instant::now();
        // The sounds are listed again now and then: a rejoin makes new ones.
        while started.elapsed() < RETRY {
            if roots(game, gui, usual).is_empty() && !sounds.iter().any(|(_, sound)| game.sound_playing(*sound) == Some(true)) {
                sleep(Duration::from_millis(15));
                continue;
            }
            *count += 1;
            match record(game, gui, usual, &sounds, folder, *count) {
                Ok((path, seconds)) => println!("  Recorded {seconds:.0} s -> {}", path.display()),
                Err(error) => println!("  The recording could not be written: {error}"),
            }
            break;
        }
    }
}

/// The screens that show now, by name.
fn open_screens(game: &Game, gui: usize) -> Vec<(String, usize)> {
    let shown = |&screen: &usize| game.class(screen) == "ScreenGui" && game.enabled(screen) != Some(false);
    game.children(gui).into_iter().filter(shown).map(|screen| (game.name(screen), screen)).collect()
}

/// What to record now: the reel, the boss bar while it shows, and screens that were not there at the start.
fn roots(game: &Game, gui: usize, usual: &HashSet<String>) -> Vec<Root> {
    let mut found = Vec::new();
    for (name, screen) in open_screens(game, gui) {
        if name == "reel" {
            found.push(Root { at: screen, texts: true });
        } else if name == "hud" {
            let boss = game.child_named(screen, "safezone").and_then(|zone| game.child_named(zone, "Boss"));
            found.extend(boss.filter(|&boss| game.visible(boss) == Some(true)).map(|at| Root { at, texts: true }));
        } else if !usual.contains(&name) && name != "shakeui" {
            found.push(Root { at: screen, texts: false });
        }
    }
    found
}

/// The sounds the god fights keep in the game, as "module.sound".
fn fight_sounds(game: &Game) -> Vec<(String, usize)> {
    let Some(passives) = game.resolve(PASSIVES) else { return Vec::new() };
    let mut sounds = Vec::new();
    for module in game.children(passives) {
        let name = game.name(module);
        if name.contains(FIGHT_MODULE) {
            let own = game.children(module).into_iter().filter(|&child| game.class(child) == "Sound");
            sounds.extend(own.map(|sound| (format!("{name}.{}", game.name(sound)), sound)));
        }
    }
    sounds
}

/// One recording being written.
struct Tape {
    out: BufWriter<File>,
    started: Instant,
    player: String,
}

impl Tape {
    fn line(&mut self, event: &str, id: usize, piece: &Piece) -> std::io::Result<()> {
        let [x, y, w, h, turn] = piece.place;
        let clean = |text: &str| {
            let text = if self.player.is_empty() { text.to_string() } else { text.replace(&self.player, "<player>") };
            text.replace([',', '\n', '\r'], " ")
        };
        let (path, text) = (clean(&piece.path), clean(&piece.text));
        let ms = self.started.elapsed().as_millis();
        writeln!(self.out, "{ms},{event},{id:x},{path},{},{x:.1},{y:.1},{w:.1},{h:.1},{turn:.1},{},{text}", piece.class, u8::from(piece.visible))
    }

    fn note(&mut self, event: &str, what: &str) -> std::io::Result<()> {
        let ms = self.started.elapsed().as_millis();
        writeln!(self.out, "{ms},{event},,{what},,,,,,,,")
    }
}

/// Records until everything has been gone for a while. The file is named a fight when more than a reel was seen.
fn record(game: &Game, gui: usize, usual: &HashSet<String>, sounds: &[(String, usize)], folder: &Path, count: u32) -> std::io::Result<(PathBuf, f32)> {
    let mut number = count;
    let taken = |number: u32| ["fight", "reel"].iter().any(|kind| folder.join(format!("{kind}-{number:03}.csv")).exists());
    while taken(number) {
        number += 1;
    }
    let path = folder.join(format!("reel-{number:03}.csv"));
    let player = game.local_player().map(|player| game.name(player)).unwrap_or_default();
    let mut tape = Tape { out: BufWriter::new(File::create(&path)?), started: Instant::now(), player };
    writeln!(tape.out, "ms,event,id,path,class,x,y,w,h,turn,visible,text")?;

    let mut pieces: HashMap<usize, Piece> = HashMap::new();
    let mut playing: HashSet<usize> = HashSet::new();
    let mut held = false;
    let mut boss = false;
    let mut now_open = roots(game, gui, usual);
    let mut looked = Instant::now();
    let mut last_seen = Instant::now();
    let mut frames = 0u32;
    while last_seen.elapsed() < LINGER {
        let frame = Instant::now();
        if looked.elapsed() >= LOOK_AROUND {
            now_open = roots(game, gui, usual);
            looked = frame;
        }
        let mut seen = HashMap::new();
        let mut inner_sounds = Vec::new();
        for root in &now_open {
            let name = game.name(root.at);
            boss |= !ORDINARY_SCREENS.contains(&name.as_str());
            read_pieces(game, root, &name, &mut seen, &mut inner_sounds);
        }
        for (&id, piece) in &seen {
            match pieces.get(&id) {
                None => tape.line("new", id, piece)?,
                Some(old) if old.path != piece.path || old.class != piece.class => {
                    tape.line("gone", id, old)?;
                    tape.line("new", id, piece)?;
                }
                Some(old) if old.visible != piece.visible || old.text != piece.text => tape.line("change", id, piece)?,
                Some(old) if moved(&old.place, &piece.place) => tape.line("move", id, piece)?,
                // Kept as it was, so a slow move still adds up to one that is written down.
                Some(old) => {
                    let old = old.clone();
                    pieces.insert(id, old);
                    continue;
                }
            }
            pieces.insert(id, piece.clone());
        }
        let gone: Vec<usize> = pieces.keys().filter(|id| !seen.contains_key(id)).copied().collect();
        for id in gone {
            if let Some(piece) = pieces.remove(&id) {
                tape.line("gone", id, &piece)?;
            }
        }
        let own = sounds.iter().map(|(name, sound)| (name.as_str(), *sound, true));
        for (name, sound, fight) in own.chain(inner_sounds.iter().map(|(name, sound)| (name.as_str(), *sound, false))) {
            let on = game.sound_playing(sound) == Some(true);
            if on && playing.insert(sound) {
                tape.note("sound", name)?;
                boss |= fight;
            } else if !on && playing.remove(&sound) {
                tape.note("sound-end", name)?;
            }
            if on && fight {
                last_seen = frame;
            }
        }
        let holds = unsafe { GetAsyncKeyState(LEFT_BUTTON) } < 0;
        if holds != held {
            tape.note(if holds { "hold" } else { "release" }, "")?;
            held = holds;
        }
        if !seen.is_empty() {
            last_seen = frame;
        }
        frames += 1;
        sleep(FRAME.saturating_sub(frame.elapsed()));
    }
    let seconds = tape.started.elapsed().as_secs_f32();
    tape.note("end", &format!("{:.0} looks a second", frames as f32 / seconds))?;
    tape.out.flush()?;
    drop(tape);
    // Nothing is ever thrown away: a fight that looks like an ordinary reel must not be lost.
    let named = if boss { path.with_file_name(format!("fight-{number:03}.csv")) } else { path.clone() };
    if named != path {
        std::fs::rename(&path, &named)?;
    }
    Ok((named, seconds))
}

fn moved(old: &[f32; 5], new: &[f32; 5]) -> bool {
    old.iter().zip(new).any(|(old, new)| (old - new).abs() >= MOVED)
}

/// Every GUI piece under `root`, and the sounds among them.
fn read_pieces(game: &Game, root: &Root, name: &str, seen: &mut HashMap<usize, Piece>, sounds: &mut Vec<(String, usize)>) {
    let mut queue = vec![(root.at, name.to_string(), 0)];
    while let Some((parent, path, depth)) = queue.pop() {
        for child in game.children(parent) {
            if seen.len() >= MAX_PIECES {
                return;
            }
            let class = game.class(child);
            let path = format!("{path}.{}", game.name(child));
            if class == "Sound" {
                sounds.push((path, child));
                continue;
            }
            if let Some(rect) = game.abs_rect(child).filter(|_| is_shape(&class)) {
                let text = if root.texts && class.starts_with("Text") { game.text(child) } else { String::new() };
                let visible = game.visible(child) == Some(true);
                seen.insert(child, Piece { path: path.clone(), class, place: [rect.x, rect.y, rect.w, rect.h, turn(game, child)], visible, text });
            }
            if depth < MAX_DEPTH {
                queue.push((child, path, depth + 1));
            }
        }
    }
}

fn is_shape(class: &str) -> bool {
    matches!(class, "Frame" | "ImageLabel" | "ImageButton" | "TextLabel" | "TextButton" | "CanvasGroup" | "ViewportFrame")
}

/// The rotation in degrees: the piece's own, else the one it is drawn with, which takes in its parents'.
/// 0 when neither makes sense.
fn turn(game: &Game, piece: usize) -> f32 {
    let read = |offset| game.process.read_f32(piece + offset).filter(|turn| turn.is_finite() && (0.01..=3600.0).contains(&turn.abs()));
    read(ROTATION).or_else(|| read(DRAWN_ROTATION)).unwrap_or(0.0)
}
