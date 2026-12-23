# Live memory findings (Roblox build version-dd5930ab197f4590, 2026-12-16)

From `fisch-macro watch 5` (5 catches, snapshots every 250 ms). Paths are from `LocalPlayer.PlayerGui`.

## Reel minigame
- `reel` (ScreenGui) exists only while reeling.
- `reel.bar` (Frame): the track. abs x=611, width 827.
- `reel.bar.fish` (Frame, width 8): the fish. Its icon is `reel.bar.fish.icon` (ImageLabel, the image id may identify the fish).
- `reel.bar.playerbar` (Frame): the player's bar. Width 248 (about 30% of the track) on Isara's rod.
- `reel.bar.progress.bar` (Frame): catch progress. Width 0 to 445, where 445 = full = caught.
- `reel.bar.progressspeed` / `reel.bar.trueprogressspeed` (TextLabel): e.g. "+35% Progress Speed", "-2% Progress Speed" (the value changes while reeling).
- No fish name or mutation text in the reel GUI. The mutation Isara sees while fishing must be somewhere else (probably a BillboardGui in Workspace near the player/bobber). Still to scrape.

## How the fish moves (for destination prediction)
The fish eases toward a target: each 250 ms step is about 0.88-0.9x the previous step (catch 1: 29, 33, 28, 27, 23, 21, 18, 15, 15, 12, 11, 10, 9, 8, 7 px). That's a geometric decay, so the stop point is about `x + v / (1 - r)` with `r` the per-step ratio, estimated live. When the step size jumps up again, the fish picked a new target. Some fish never move (catches 2, 4, 5).

## Aquarium
- `hud.safezone.topbar.PersonalAquarium` (TextButton "Aquariums")
- `hud.safezone.PersonalAquarium` (Frame, Visible when open), with `Close` (TextButton)
- `hud.safezone.PersonalAquarium.More.FishFood.FoodList` (Frame holding the food cards)

## After a catch
No `fishinfo` under the character after these catches (the rod was still equipped, not a held fish). Fish info for the catch log needs another source; scrape Workspace/backpack next.

## Shake (scraped 2026-12-17, dumps/shake_*)
- `LocalPlayer.PlayerGui.shakeui` (ScreenGui) exists only during the shake phase; it's removed when the reel starts.
- The button: `shakeui.safezone.default` (ImageButton, text label `title` = "SHAKE"). Only one button at a time.
- After each shake the button reappears somewhere else with a grow-in animation: 37 px -> 142 px over about 0.19 s. Its centre stays the same during the animation, so click mode can click `AbsolutePosition + AbsoluteSize / 2` the moment it appears, without waiting.
- Isara's manual pace was one shake every ~0.4-0.6 s (9 shakes in 4.3 s in one cast).

## Falling stars on the bar (2026-12-17, dumps/boss_167.txt)
- Seen once in 170 reels, while reeling a "Big Flowed Northstar Shark" (20738.8 kg, 0.09%) with Noiseform. Caught after 17.9 s.
- `reel.bar.starTemplate` (Frame, 41x41) appears at a fixed x on the bar (y = bar), one per star; several stack up (x 1026, 1023, 992, 940, 875 ... within about 1 s from t=5.5 s).
- Its child `star` (Frame) with an ImageLabel `star` (image 100849413703844) travels from above down toward the starTemplate spot. `explode` (ring1, ring2, shockwave) plays at impact. Sounds: `reel.fall`, `reel.impact`.
- Each starTemplate is aimed at the playerbar centre when it appears; the star falls at about 2 track widths per second and hits 0.45-0.57 s after it shows. One volley of 7 hits cost about 0.9% progress each (one capture). Unknown: whether the stars belong to the fish or the rod.

## Boss attacks on the bar (2026-12-21)

From one fight in the first Wrath of Olympus zone, recorded read-only about every 8 ms with the boss recorder, reeled by hand with Castbound (screen 2048x1280). One capture, so the counts are small.

- **Sword**: a `reel.ImageLabel` (73.7x127.1) level with the track, standing still. Sound `SwordAppear` as it shows. It swings from 1.0 s to 1.1 s (turn 0 to +120 or -120 degrees; the side only shows once it swings) and strikes 1.16 s after it shows, then stays until about 1.46 s. 3 of 5 swords hit (the sixth was cut off by the end of the reel): -10 to -12 % progress each. At the hits the bar reached to 37 px from the sword's centre or nearer; at the misses it was 100 px or more away.
- **Arrow**: a `reel.ImageLabel` (200.7x127.1) that starts 5 % of the screen outside the left or right edge. Sounds `ArrowLaunch`, `ArrowImpact`. It crosses at a steady speed and every arrow follows one arc: `y/H = 0.5656 + 0.8986 (t - 0.2)^2`. It lands about 0.78 s after launch. The landing worked out 60 ms after launch was within 6 px of the truth on all 4 arrows. 2 of 4 hit: -3 and -4 % progress.
- **Spear**: `reel.bar.Frame` (66 px wide, shrinking) marks the spot, sound `SpearWarning`. 0.6 s later the frame goes and a `reel.ImageLabel` (331.8x205.3) falls on that spot. It crosses the track 1.6 s after the warning; `reel.DodgeText` "DODGE!" showed then, with the bar clear of it. What a hit costs is not known.
- `reel.violentSlash` with -5 % at one point has no attack to go with it: unexplained.
- Isara also sees arrows in short bursts of 3 or 4, attacks at the same time, a "mid area", and spears and single attacks that cost more. The recording has overlaps but no burst and nothing for the mid area.
- **What losing the fish costs** in that fight: about 14 % a second lost with the fish out, 12 to 28 % a second gained with it in. A dodge that leaves the fish for a second costs more than most hits. It differs by rod and boss (the wiki says the Olympian Devil loses it slowly), so `src/reel/stakes.rs` measures it during the fight.
- The boss does not aim at the bar: 11 landings from 0.23 to 0.79 of the track, 6 to 548 px from the bar.
- The unexplained -5 % is probably the "bite" of that area (wiki: 15 % of the current progress, at random). It cannot be dodged.
- **A hit takes its progress in one frame**: all five recorded hits show as a single drop within 20 ms of the predicted strike. So `src/reel/damage.rs` measures what each attack costs from the drop and the dodge uses that, kept from catch to catch until the macro closes. A drop with no hit (the bite), different attacks landing together and an emptied bar are left out. The log says "Boss spear took ... % progress a hit". No wiki or guide gives a number for any attack (searched 2026-12-21).
- `src/reel/route.rs` plans the way through in time: clear one attack, then the next, a light hit over a heavy one, and no dodge that costs more than the hit. The room kept beside an attack grows with the game's frame time.
- Sim, 1000 random fish (`a_thousand_random_fish`: random fish, bar, control, attacks, damage and rates): caught 944 with the timed route, 864 with the old one-safe-spot dodge, 842 without dodging. Weights from 0.5 to 1.4 times the measured cost of losing the fish did equally well (943 to 944); half is used, as it takes the fewest hits.
- `src/reel/boss.rs` reads all three; `src/reel/hazard.rs` and the dodge treat them as they treat stars. `fisch-macro livereel` (dev-tools) shows them live.
