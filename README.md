# Lurebound: free Fisch macro for Roblox

A free, open-source **Fisch macro** for Windows: auto fishing with auto cast, auto shake and auto reel, plus harpoon, totems, aquarium, rod swapping, auto enchant and auto appraise. No key, no ads, no account.

**[Download the newest version](https://github.com/Isaraiscool/lurebound-fisch-macro/releases/latest)** (Windows 10 or 11, 64-bit)

Made by @CashierGamingz

## Quick start

1. Install it. Windows may say "Windows protected your PC", because the app has no paid signing certificate: click **More info**, then **Run anyway**.
2. Open Roblox, join Fisch and hold your rod in hotbar slot 1.
3. Open Lurebound and press **F1**. Press F1 again to stop.

Using a macro can get your account banned. Read [Use at your own risk](#use-at-your-own-risk) first.

## What it does

- Casts, shakes (Enter mode, or Click mode on the shake button) and reels by itself.
- Reel controller written for this project: it predicts where the fish will stop and learns how fast your bar moves during each catch, so enchants like Agility and any bar size work without tuning.
- Dodges falling stars on the reel bar when the dodge can work; an optional Perfect catch setting keeps the fish centred and dodges every attack.
- Noiseform zones: matches the warning to the zone with the same symbol and gets the bar onto it before the beam.
- Auto aquarium (optional, off by default): feeds fish food every hour between catches, and can buy one of each shop food first.
- Auto totem (optional, off by default): uses a totem from your hotbar between catches, learns what it changes (weather, time or event) and uses it again when that ends. Keep the totem out of slot 1, where the rod goes.
- Updates: at start the app asks the public releases page for a newer version. The Update button downloads the installer, checks its SHA-256 and starts it. Only a plain request is sent.
- Auto enchant (Settings > Enchant): hold a relic and press Start; it rolls the rod in hotbar slot 1 until the rod card shows an enchant you listed, then stops. It also stops when the relics or the allowed rolls run out, and F1 stops it.
- Auto harpoon (Mode: Harpoon): equips the harpoon gun, aims ahead of a swimming fish on screen and shoots, then clicks each PULL! button in the minigame until the fish is in. It never clicks CURSE! and never moves your character.
- Rod swapper, rod profiles and auto rod recharge (Rod tab), and auto appraise (Appraise tab, pays C$ for each try).
- Everything is free and on for everyone: no key, no account. Players get `installer/README.txt` with the setup.
- Rod line on the Main tab: rod name, enchants, affix and live stats.
- Discord alerts through your webhook: hunts, events, rare catches and a session summary.
- Deep logs (Settings > App, "Deep logs (debug)"): records every reel tick, reel screen snapshots, every chore step and harpoon detail to macro.log and dumps/, for bug reports.
- Reads the game from memory only. It never writes to Roblox; input is normal mouse and keyboard events.
- Stops on its own when Roblox disconnects, when you leave Fisch, or when reads go bad.

## Configs

Two configs, switched on the Main tab: **Dynamic** (adaptive reeling) and **Precise** (tighter, more careful reeling). Each keeps its own cast, shake and reel settings. The Mode switch picks Rod fishing or Harpoon. Settings save to `settings.json` as you change them.

## Files

Everything lives in `%APPDATA%\fisch-macro\`:

| File | What it is |
|---|---|
| `settings.json` | your settings and both configs |
| `offsets.json` | the last offsets that worked for your Roblox build |
| `catches.csv` | every catch: time, fish, mutation, weight, chance, duration, result, config, rod, shake mode and time |
| `macro.log` | activity log, capped at 5 MB |
| `dumps\` | state exports from the export hotkey, for bug reports |

## Offsets

Roblox moves things around in memory on every update. The macro fetches the matching offsets once per Roblox build from public sources (a custom URL you set, then the 0x67 and imtheo feeds; the OpenMacro feed is an optional switch, off by default), checks them against the game, and only then saves them. If no source answers, it uses the saved copy for that build.

## Installing

Download the newest setup from the [releases page](https://github.com/Isaraiscool/lurebound-fisch-macro/releases).

Run `fisch-macro-setup-<version>.exe`. It installs for your Windows user only (no admin needed) into `%LOCALAPPDATA%\Programs\fisch-macro`, adds a Start menu shortcut (and a desktop one if you tick it), and can be removed from Settings > Apps. Uninstalling keeps `%APPDATA%\fisch-macro`, so your settings survive a reinstall or update. To update, run the newer setup over the old one.

## Running it

Open fisch-macro from the Start menu. `F1` starts and stops (changeable in Settings).

## Building

- `cargo build --release` builds the app players get.
- `installer\build.ps1` builds the app and the installer into `target\installer\` (needs Inno Setup 6: `winget install JRSoftware.InnoSetup`).
- `cargo build --release --features dev-tools` adds the developer tools, never shipped: `fisch-macro explorer` (read-only memory explorer), the read-only checks `info`, `tree <path> [depth]`, `find <text> [root] [depth]`, `reel`, `cast`, `rod`, `shake`, `watch [catches]`, `beams [catches]`, and `dry [seconds]` / `live [seconds]` timed runs.

## License

Copyright (C) 2026 Isara. Free software under the [GNU General Public License, version 3](LICENSE): you may use, change and share it, and anyone who shares a changed version must share its source under the same licence. There is no warranty.

**Not covered by that licence:** the totem and rod pictures in `assets/totems` and `assets/rods` show items from Fisch and belong to their owners. They are here only so players recognise the items.

Open-source components keep their own licences: see [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt) and [assets/fonts/OFL.txt](assets/fonts/OFL.txt). The logo and pin icons are [Phosphor Icons](https://phosphoricons.com) (MIT, Copyright (c) 2023 Phosphor Icons).

## Not affiliated

This is an unofficial fan project. It is not made, endorsed or supported by Roblox Corporation, the developers of Fisch, or OpenMacro. "Roblox" and "Fisch" are the names of their owners' products and are used here only to say what this tool works with. This project uses none of their code or logos.

## No warranty

Provided as is, with no warranty of any kind (see sections 15 and 16 of the [LICENSE](LICENSE)). You use it at your own risk.

## Use at your own risk

Reading Roblox memory and automating gameplay breaks Roblox's Terms of Use and may break Fisch's rules. Accounts that use it can be banned. Only use an account you own and are willing to lose.
