# Offset sources

Checked live on 2026-12-17 with plain read-only GET requests. This file records what each public source serves and how its names map to our 29 keys (`docs\REWRITE_SPEC.md` 2.4.2). The code that uses it is `src\offsets.rs`.

Only the Roblox build name (`version-<hex>`) is ever sent. Release builds bundle no offsets from any of these sources.

## Summary

| Id | Asked by default | Works | Has the build Roblox runs today (`version-dd5930ab197f4590`) |
|---|---|---|---|
| `custom` | only when a URL is set | not checked live (no URL to check) | - |
| `0x67` | yes | yes | no, only three builds from April 2026 are listed |
| `imtheo` | yes | yes | no, answers 404 for it |
| `openmacro` | yes, since 0.3.5 (was opt-in) | yes | yes |

So on the day of the check, a default setup gets "not published" from both default sources for the running build. Only the opt-in OpenMacro API had it.

## 0x67 (`https://brn3d.github.io/0x67`)

A static GitHub Pages site. Its folders are not platforms. There is one folder per dumper, each for the Windows player. Only the `theo` folder is asked (owner decision, 2026-12-17). The other two are listed for the record:

| Folder | Per-build file | Shape | Our keys it lacks |
|---|---|---|---|
| `theo` | `Offsets.json` (capital O) | grouped by class, decimal numbers | `NameContainer` only |
| `jonah` | `offsets.json` | grouped by class, decimal numbers | `NameContainer`, `StringLength` (default 16 is used), `Image`, `ScreenGuiEnabled` |
| `0x108` | `offsets.json` | flat, hex strings | `NameContainer`, `Image`, `TextColor3`, `AbsolutePosition`, `AbsoluteSize` |

- Index: `https://brn3d.github.io/0x67/<folder>/index.json` is `{ "versions": ["version-<hex>", ...] }`, oldest first.
- One build: `https://brn3d.github.io/0x67/<folder>/<version>/<file>`, where `<version>` is the full build name including the `version-` prefix.
- The code asks the `theo` folder only: its index first, then the build's file when the index lists the build. A build the index does not list is "not published" with no further request. The `jonah` and `0x108` folders are never asked.
- Listed on the day of the check: `theo` and `jonah` had `version-2e6461290a3541f5` and `version-9d412f44a6fe4081`; `0x108` had `version-26c90be22e0d4758` and `version-9d412f44a6fe4081`.
- Why only `theo`: it is the one folder that gives every key the GUI check needs. A feed from `jonah` (no `ScreenGuiEnabled`) or `0x108` (no absolute rectangle) would pass the tree probe but could not pass the GUI check in a joined game.

The flat file names its build under `RobloxVersion`. The `theo` file names it under `Roblox Version`, the `jonah` file under `metadata.roblox_version`.

## imtheo (`https://offsets.imtheo.lol`)

Usable. An Express service behind Cloudflare.

- One build: `https://offsets.imtheo.lol/<version>/offsets.json` (decimal numbers). HTTP 404 with a small JSON error body means the build is not published.
- Same shape as the `theo` folder of 0x67: build under `Roblox Version`, sections under `Offsets`.
- Also there, not used: `/offsets.json` (the latest build only), `/<version>/offsetshex.json`, `/<version>/types.json`, `/roblox/version` (the newest Roblox build name as text), `/mirrors.json` (lists `offsets.femboythighs.org` and `offsets.uwuhook.club` as mirrors; not checked).
- It answered for `version-9d412f44a6fe4081` and `version-26c90be22e0d4758`, and 404 for the running build.

## openmacro (on by default since 0.3.5)

- One build: `https://openmacro.net/api/v2/offsets/<version>`, mirror `https://swift-proxy.openmacro.workers.dev/api/v2/offsets/<version>`. HTTP 404 means not published.
- Body: `{ "version": "version-<hex>", "source": "<where they got it>", "offsets": { "<section>": { "<field>": <integer> } } }`. The sections and fields are the same as in the `theo` shape, so one name table serves both. Its own `source` field named `https://offsets.imtheo.lol` in the answer that was checked.
- It answered for the running build and 404 for the two April builds.
- The mirror is asked only when the first host gives no usable answer. The mirror was not exercised live.

## Name tables

Flat shape (`0x108` folder). Sixteen keys have our name already: `FakeDataModelPointer`, `FakeDataModelToDataModel`, `VisualEnginePointer`, `VisualEngineToDataModel1`, `VisualEngineToDataModel2`, `PlaceId`, `GameId`, `LocalPlayer`, `Name`, `ClassDescriptor`, `ClassDescriptorToClassName`, `Children`, `Parent`, `StringLength`, `Value`, `ScreenGuiEnabled`. The rest:

| Their name | Our key |
|---|---|
| `Dimensions` | `ViewportDimensions` |
| `viewmatrix` | `ViewMatrix` |
| `TextLabelText` | `Text` |
| `FrameVisible` | `Visible` |
| `FramePositionX` | `Position` |
| `FrameSizeX` | `Size` |
| `Primitive` | `PartPrimitive` |
| `Position` | `PrimitivePosition` |

Grouped shape (`theo` and `jonah` folders, imtheo, openmacro). Where two rows give one key, the first that is present wins.

| Their section | Their field | Our key |
|---|---|---|
| `FakeDataModel` | `Pointer` | `FakeDataModelPointer` |
| `FakeDataModel` | `RealDataModel` | `FakeDataModelToDataModel` |
| `VisualEngine` | `Pointer` | `VisualEnginePointer` |
| `VisualEngine` | `FakeDataModel` | `VisualEngineToDataModel1` |
| (none) | (none) | `VisualEngineToDataModel2`, filled from `FakeDataModelToDataModel` by `flatten` |
| `VisualEngine` | `Dimensions` | `ViewportDimensions` |
| `VisualEngine` | `ViewMatrix` | `ViewMatrix` |
| `DataModel` | `PlaceId` | `PlaceId` |
| `DataModel` | `GameId` | `GameId` |
| `Player` (theo), `Players` (jonah) | `LocalPlayer` | `LocalPlayer` |
| `Instance` | `Name` | `Name` |
| `Instance` | `ClassDescriptor` | `ClassDescriptor` |
| `Instance` | `ClassName` | `ClassDescriptorToClassName` |
| `Instance` | `ChildrenStart` | `Children` |
| `Instance` | `Parent` | `Parent` |
| `Misc` | `StringLength` | `StringLength` |
| `Misc` (theo), `Value` (jonah) | `Value` | `Value` |
| `GuiObject` (theo), `TextLabel` (jonah) | `Text` | `Text` |
| `GuiObject` | `Image` | `Image` |
| `GuiObject` (theo), `TextLabel` (jonah) | `TextColor3` | `TextColor3` |
| `GuiObject` | `Visible` | `Visible` |
| `GuiObject` | `Position` | `Position` |
| `GuiObject` | `Size` | `Size` |
| `GuiObject` | `ScreenGui_Enabled` | `ScreenGuiEnabled` |
| `GuiBase2D` | `AbsolutePosition` | `AbsolutePosition` |
| `GuiBase2D` | `AbsoluteSize` | `AbsoluteSize` |
| `BasePart` | `Primitive` | `PartPrimitive` |
| `Primitive` | `Position` | `PrimitivePosition` |

No source publishes `NameContainer`.

## How the mapping was checked

- For `version-9d412f44a6fe4081` the three 0x67 folders and imtheo were compared key by key. They agree on every mapped key except the ones below, which is what settles the mapping by meaning.
- For the running build the OpenMacro answer, mapped with the grouped table, passed `Game::probe` in a joined Fisch session (tree, `Enabled` byte and absolute rectangle of the ScreenGuis), and the read-only `info`, `rod`, `reel` and `tree` commands read sane values.

Where the dumpers disagree for the same build (not settled, no game on that build to test against):

| Our key | `theo` / imtheo | `jonah` | `0x108` |
|---|---|---|---|
| `Text` | 0xDC0 | 0xA60 (`TextLabel.Text`; `TextButton.Text` is 0xCE0) | 0xA60 |
| `ScreenGuiEnabled` | 0x4CC | (none) | 0x50D |
| `AbsolutePosition` | 0x110 | 0x10C | (none) |
| `FakeDataModelPointer` | 0x7A8F908 | 0x7A939A8 | 0x7A8F908 |

The `jonah` and `0x108` names for text are per class (`TextLabel`), while our single `Text` key is read on every text object. That is one more reason to trust only the `theo` shape for the GUI.

## Checking again

`src\offsets.rs` has one ignored test that asks each source by itself and prints its answer:

```
set FISCH_MACRO_LIVE_BUILD=version-<hex>
cargo test live_sources -- --ignored --nocapture
```
