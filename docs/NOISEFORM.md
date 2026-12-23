# Noiseform rod minigame (from Isara, 2026-12-16)

## Zones (the "!" warning)
- During the reel, 3 zones can spawn on the bar (each about 12% of the track, each with a shape in the middle). It's a 50% roll every 3 s, with a 3.5 s cooldown.
- Before they spawn, 3 warnings flash. Their shape matches the correct zone (e.g. a green circle). In memory: `reel.RhythmicOverlay.BeamWarning1/2/3`.
- Then a beam strikes for 0.15 s. Bar on the correct zone gives +20% progress. Bar on a wrong zone gives -28% control.
- While zones are up, progress loss is 33% lower.
- Catching the fish without ever hitting a wrong zone gives a 33% chance at the Rhythmic mutation (green gradient at the bottom of the minigame).

Macro: read the warning's image id and find the zone with the same shape. Before the beam, the bar must overlap that zone. Rules from Isara:
- Only overlap is needed, not full cover.
- Touching a wrong zone is fine as long as the bar also touches the correct one at the strike.
- Split the bar between the fish and the correct zone: place it so it overlaps the zone and covers as much of the fish as it can.
- If the fish is too far to cover both, stick to the zone until the beam has struck, then go back to the fish.
- There's a short gap between the last warning and the strike. That's the window to get onto the zone: start moving as soon as the correct zone is known, and hold position through the strike. Measure the gap from dumps/beams.txt; the bar's learned speed tells the controller how early it must leave the fish. Zone positions and image ids come from `fisch-macro beams` (dumps/beams.txt).

## Measured live (beams run 1, dumps/beams_run1.txt)
- Zones: `reel.bar.beamZone` x3 (Frames, 99 px wide = 12% of the 827 px track), all at once.
- The strike comes about 2.11 s after the zones appear (10.157 -> 12.268, 3.130 -> 5.260, 3.149 -> 5.260).
- Strike: `reel.bar.Laser` x3, one centred on each zone, 20 px wide then shrinking to 0 over ~0.25 s. The zones disappear ~0.15 s after the laser appears.
- Correct zone in these catches (the one Isara's bar was on at the strike): middle zone (946), 1080, 1263.
- Each zone has `Pattern` (ImageLabel, always rbxassetid://300134974) and `Symbol` (ImageLabel, the shape). The 3 symbols seen: rbxassetid://78067641773696, rbxassetid://77874785340452, rbxassetid://121388697838430 (run 2, dumps/beams_run2.txt).
- The warnings are direct children of `reel` (`reel.BeamWarning1/2/3`, ImageLabel, centred, 489 px), not under RhythmicOverlay. Run 3 records their image ids to match a warning to its zone symbol.

## Confirmed (run 3, dumps/beams.txt)
- **The warning's `Image` equals the correct zone's `Symbol.Image`.** In all 3 zone rounds the warning was rbxassetid://77874785340452, and the zone with that symbol was the one Isara's bar was on at the strike (zones at 1091, 665, 1202).
- Timeline per round: warning appears (~2.18 s into the reel), zones appear ~0.9 s later, strike ~2.0 s after that. So about 2.9 s from the warning to the strike, and 2.0 s from knowing where the zone is.
- Isara's bar also touched a wrong zone in 2 of 3 rounds and still got it right, which matches "wrong is fine if also touching the correct one".
- Speed target (Isara): be on the zone within about 1 s of the zones appearing, well inside the ~2 s window. If bouncing the bar off a track edge gets it there faster than braking and reversing, use the bounce. The controller's learned bar physics must include the edge bounce (measure its restitution live) so the planner can compare both paths.
- Controller rule: when `reel.BeamWarning*` is visible, remember its image id. When the 3 `bar.beamZone` appear, pick the one whose `Symbol` image matches, and keep the bar overlapping it (split with the fish where possible) until the `Laser` frames have fired.

## Leave time (Isara, 2026-12-17)
- Going to the zone the moment it shows wastes about 2 s of progress away from the fish. Rule: work out the bar's travel time from its speed and distance, and leave so it is on the zone 200 ms before the strike.
- While zones are up the bar stays with the fish (or on the split spot when one bar position covers both). Each tick: strike time = zones appeared + gap; travel = planner time (straight or bounce route) from the bar's position and speed until it can hold the zone goal; it leaves when strike - travel - 0.2 s is reached, counting where one more tick of either push would put it. Once it has left it stays until the lasers have fired.
- Gap = the shortest zones-to-Laser time of the last 3 rounds, 2.0 s until one is measured. It is kept between catches.
- It leaves at once, as before, when the bar physics are not learned yet, when the zone is out of the planner's 3 s horizon, or when a hazard (star) is on screen.
- Sim (src/reel/sim.rs), 288 rounds: 288/288 correct before and after; fish in bar 0.868 -> 0.908 over the catch, 0.734 -> 0.850 while zones are up. The bar lands a median 0.35 s before the strike.

## Star Beam (arrows)
- Every 0-10 s, a Star Beam runs for 2.25 s: 10 arrows fall, starting every 0.5 s and speeding up to every 0.1 s. Each arrow is +2% progress.
- Out of scope (Isara, 2026-12-17): the macro ignores Star Beam arrows.
