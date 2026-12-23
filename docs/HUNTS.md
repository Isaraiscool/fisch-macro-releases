# World state, events and hunts (read live 2026-12-17, game version 2.14.2.1)

Read with the read-only CLI (`find`, `tree`). Player names and the server's region values are left out on purpose: never log or send them.

## ReplicatedStorage.world (Configuration): the server's world state

StringValues (text in `value`):

| Child | Example | Meaning |
|---|---|---|
| `weather` | `Rain` | current weather |
| `weather.squall` | `None` | squall layer (e.g. Tropical Squall) |
| `weather.astral` | `Abyssal Alignment` | astral layer |
| `weather.sovereign` | `Sovereign Storm` | sovereign layer |
| `weather.meteorological` | `Aurora Borealis` | meteorological layer |
| `cycle` | `Night` | Day or Night |
| `season` | `Autumn` | season |
| `event` | `Shiny Surge` | server event (Mutation Surge, Shiny Surge, ...); `None` when none |
| `admin_event` | `None` | admin event |
| `version` | `2.14.2.1` | Fisch version |
| `clientWeather` | `` | unused here |
| `region_*` | (server location) | never read or send |

BoolValues: `blizzard_active`, `meteor_active`, `timeSpedUp`. NumberValues: `luck_*`, `totemInUse`, `uptime`, `cycle_*` and others. The CLI shows numbers and bools as raw bytes; the reader needs the right value type per class (BoolValue = one byte, NumberValue = f64).

Folder `scylla` has `scylla_firstPart/secondPart/thirdPart` (bool) and `scylla_startedAt` (number).

## Workspace.zones.fishing: hunts and migrations

Children are fishing zones (Parts). Normal map zones have one name (here 29 children named `North Pole`, one per part, each with `CrabZone` and `Abundance` StringValues). Event spawns appear as extra children with their own names: right now `Whales` and `Orcas` (migrations), each with spawn folders. A hunt or migration starting = a new child name; ending = it is gone.

Detecting: keep the set of child names; names that are new since the last scan are event spawns. A baseline taken at attach would miss one already running, so also report every name that is not a regular map zone (the map zone names repeat many times and carry `Abundance`).

## Other places

- `Workspace.world.events` (Folder): empty while no world event was running; may fill during one.
- `Workspace.world.weather`: weather models (e.g. `Blizzard`).
- `Workspace.EventParts`: static spawn paths per hunt (Megamouth, Livyatan, Monstrous Cusk, Abaia, Olympian Devil, The Great Turkey, Global Migration, Starfall, Dreadfin hunt pools). Static: present all the time, so not a signal.
- `LocalPlayer.PlayerGui.hud.safezone.worldstatuses`: the icons top right. `weatherN.tooltip` and `cycle1/season1/event1.tooltip` TextLabels carry the names (e.g. `Rain`); hidden tooltips, readable text.
- `LocalPlayer.PlayerGui.hud.safezone.announcements`: `catch.Main` holds catch messages; other templates (`popupNotif`, `thoughtbig`) live under `announcer`.

## Not confirmed

No hunt (Megalodon, Kraken, Great White, ...) was running during the scan, only the Whales and Orcas migrations, so a hunt's own zone name is not seen yet. The detector should report any new non-map zone name as-is.
