# Rod switching: where rods live (read live 2026-12-17)

Read with the read-only CLI. Player names left out.

- The hotbar (`PlayerGui.backpack.hotbar`) has `ItemTemplate` ImageButtons; each has `ItemName` (TextLabel, e.g. "Propensity Spirit Noiseform", "Equipment Bag") and `TextLabel` with the slot number ("1".."9"). Slot 1 holds the equipped rod, slot 3 the Equipment Bag here; slot numbers differ per player, so find the bag by its ItemName.
- Owned rods are not Tools in `LocalPlayer.Backpack` (no `rodClient` there); only the equipped rod is a Tool on the character.
- The Equipment Bag opens `PlayerGui.hud.safezone.equipment` (Frame, hidden when closed). `Header.Categories.Label` reads "Fishing Rods" on the rods page; `Header.IgnoreList.Search` is a search box.
- Rod cards: `equipment.Container.Rods.Main.ScrollingFrame.<RodName>` (Frame named after the rod, e.g. `Castbound`, `Noiseform`), each with an `Equip` TextButton (abs rect readable) and `Rod`, `Stats`, `RodImage` children. The scrolling frame holds every owned rod; cards outside the view have off-screen rects, so the list must be scrolled (or searched) until the card's Equip button is inside the frame's rect before clicking.
- `PlayerGui.backpack.inventory` is the item inventory (fish, with Appraise/Enchant/Sell top buttons), not rods.

Switching plan: only between catches (macro idle in the cast cycle), focus guard on, mouse never held: press the bag's hotbar number, wait for `equipment` visible and the rods page, click the search box (`Header.IgnoreList.Search`), type the rod name (Isara's choice: use the search bar, not scrolling), wait until the card is the visible one, click its `Equip`, close the bag, then re-read the equipped Tool name to confirm. Any failed read = give up and keep fishing with the current rod.
