# Auto harpoon: implementation plan (planner output, 2026-12-17)

Every step ends with: `cargo test --target-dir target/sp`, `cargo clippy --all-targets --target-dir target/sp -- -D warnings`, and the same clippy with `--features dev-tools`.

## Facts
- `Game::view_matrix` (`src/instance.rs`) is gated `#[cfg(feature = "dev-tools")]`; un-gate it. `part_position` and `viewport_size` are normal.
- `src/fakegame.rs` has no PartPrimitive/ViewMatrix layout. Aquarium tests use a hand-written fake Game/Window/Pad inside `src/aquarium/mod.rs` tests; harpoon does the same.
- `input::Key` only has `Enter, Backslash, Digit1, T`. Equipping from another slot needs new keys.
- "Running" is `machine.status().phase != Phase::Off` in worker and `ui/main_tab.rs`. Harpoon needs its own running state in `Snapshot`.
- `worker.rs` `work()` is the single dispatch point; `with_io` shows how ports are built.

## Steps
1. Un-gate the view matrix.
2. Pure maths `src/harpoon/project.rs`: `project(m, p, viewport) -> Option<(f32,f32)>` (moved from `cli.rs` fn `harpoon`, w > 0.1 rule; cli calls it); `lead(prev, now, ahead)` velocity capped MAX_SPEED 20 studs/s, zero if samples > 500 ms apart; `pick(candidates, viewport)` inside viewport shrunk by EDGE_MARGIN 40 px, nearest to centre. Tests: point in front -> centre column; behind -> none; lead = pos + v*t; stale -> no lead; pick nearest centre; edge fish not picked.
3. Keys in `src/input.rs`: Digit2..Digit9 (scan codes 0x03..0x0A), `Key::digit(slot) -> Option<Key>` for 1..=9; update exhaustive matches. Test scan codes.
4. State machine `src/harpoon/mod.rs` mirroring aquarium:
   - `RoamingFish { id, name, position }`, `Pull { rect }` (live visible safezone.pull only), `enum Harpoon { Equipped, InSlot(usize), Missing, Unknown }`
   - `trait HarpoonGame { viewport, view_matrix, roaming_fish, harpoon, minigame_open, pull, progress (0..1) }`
   - `Ports { game, window, input }`, `Event { Shot{fish}, Missed, Caught{fish,duration}, Lost{fish}, Paused, Resumed, Stopped(String) }`
   - `Hunter { new(HarpoonSettings), start, stop, update(now, ports) -> Vec<Event>, status() -> HarpoonStatus, is_running() }`
   - Stages Equip, Seek, Aim{target,press_at}, Shot{since}, Minigame{since, clicked_this_appearance, last_size}, Rest{until}.
   - Constants: EQUIP_WAIT 600 ms, EQUIP_TRIES 3 (then Stopped("no harpoon gun found")), NO_FISH_LOG_GAP 5 s, AIM_SETTLE 60 ms, CLICK_HOLD 50 ms, LEAD_TIME 250 ms default, HIT_WAIT 2500 ms (miss -> Seek), PULL_MAX 200.0, PULL_READY 0.6, PULL_GONE 0.15 (re-arm; also re-arm when centre jumps > 40 px), MINIGAME_CAP 20 s, REST 700 ms, MISS_SKIP 3 (same fish missed 3x skipped 30 s).
   - Rules: not foreground -> release, Paused, no input; click only inside client rect; pull clicked once per appearance; progress >= 0.98 or minigame closed -> Caught if last progress >= 0.9 else Lost; any InputError -> release + Stopped.
   - Tests (fake Game/Window/Pad): unequipped harpoon equipped by slot key; no harpoon stops after 3 tries; no fish waits and clicks nothing; click lands ahead of moving fish; shot without minigame is a miss and next fish tried; pull clicked once per appearance; small pull not clicked; full bar is a catch; minigame over cap ends Lost; nothing clicked while Roblox not in front; stop releases the button.
5. Memory reads `impl HarpoonGame for MemoryGame` in `src/game.rs`: ROAMING "Workspace.active.roamingFish" (rarity folders -> fish models -> `Hitbox` Part), MINIGAME "harpoonMinigame", HARPOON_SUFFIX "Harpoon Gun". `pull()` takes only direct child `safezone.pull` with visible == Some(true) and valid abs_rect; never descends into `buttonTemplates`, never returns `curse` or `darkpull`. `harpoon()`: equipped if Character has a Tool whose name ends with the suffix; else index of the hotbar slot whose item name ends with suffix (sort slots by abs_rect.x). Progress = progress.bar width / progress width. Tests with GUI-only trees where cheap.
6. Settings: `enum Mode { Rod, Harpoon }` (serde lowercase, default Rod); `mode`, `harpoon_lead_ms` 250 (0..=1000), `harpoon_rest_ms` 700 (200..=5000); `SectionsOpen.harpoon` false. Tests: defaults, clamps, old settings load in Rod mode.
7. Worker: `hunter: harpoon::Hunter`; `Snapshot.harpoon: Option<HarpoonStatus>`; `start()` branches on mode; `work()` in Harpoon mode ticks the hunter and skips `tick_macro` and aquarium; `is_running()` covers both; stop/panic/drop/detach stop the hunter. Caught/Lost -> CatchRecord (fish = model name without `_<id>`, config "Harpoon"). status_line harpoon texts. Tests: harpoon mode never casts the rod; a harpoon catch is counted; stop ends a hunt.
8. UI: main_tab "Mode" segmented row (Rod fishing | Harpoon) above Config, `MainAction::Mode(Mode)`, running reads snapshot.harpoon; hide Config row in Harpoon mode. settings_tab fold "Harpoon" with the two numbers. Tests: layout draws.
9. Docs: update docs/HARPOON.md.

## Live-test risks
GUI inset between projection space and AbsolutePosition (~58 px top bar); hotbar order; click hold/range/cooldown; HIT_WAIT and LEAD_TIME guesses; pull max size varies; curse unknown; how an escape shows; camera moving after a shot.
