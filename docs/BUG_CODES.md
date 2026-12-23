# Bug codes

The window shows a code after every problem, such as `Cast timed out · E301`, and macro.log gets a
`Bug code E301: …` line the first time each code shows. On the Log tab, **Copy bug report** copies the
version, status, codes and the last log lines. The report never holds the licence key, the machine ID or
the Discord webhook.

| Code | Meaning | What to try |
|---|---|---|
| E201 | No offsets site has this Roblox build yet | Wait: sites post offsets a few hours after a Roblox update. Retry later. |
| E202 | The offsets sites could not be reached | Check the internet, then press Retry. |
| E203 | The offsets do not fit this Roblox build | Press Retry. If it stays, the sites have wrong offsets: send the report. |
| E301 | The cast timed out | Check the rod is equipped and you stand at water. |
| E302 | Roblox disconnected | Rejoin, then Start. |
| E303 | The game is not Fisch | Join Fisch, then Start. |
| E304 | A game object the macro reads went away | Usually a respawn or teleport. Start again; send the report if it repeats. |
| E305 | A memory read failed | Start again; send the report if it repeats. |
| E306 | A memory read gave a bad value | Offsets may be off for this build: press Retry, send the report if it repeats. |
| E311 | No harpoon gun found | Put the harpoon gun in the hotbar. |
| E312 | The harpoon minigame would not close | Close it by hand, then Start. |
| E399 | The macro stopped by itself | Send the report. |
| E401 | A totem could not be used | Check the totem is in the hotbar. Tried again in 2 min. |
| E402 | The rod's Power could not be refilled | Scroll the inventory (G) so a plain Enchant Relic shows; tried again in 5–10 min. |
| E403 | Rod swap failed | Check the Equipment Bag is in the hotbar and the wanted rod's name matches its card exactly. Tried again in 5 min. |
| E404 | Appraise failed | Auto appraise stopped on something it did not expect (the note quotes it). Stand at the Appraiser with the fish in hand, keep the camera still and Roblox in front, then press Start again. |
| E501 | The aquarium was skipped | Tried again later by itself. |
| E502 | The aquarium was turned off until the next Start | Several skips in a row: send the report. |
| E503 | The aquarium run broke off | Fishing goes on; send the report if it repeats. |
| E601 | Enchanting stopped on a problem | Read the note; send the report if unclear. |
| E801 | The settings could not be saved | Check disk space and that the app folder is writable. |
| E802 | A hotkey could not be set | Another program holds that key: pick another in Settings. |
| E901 | Internal error in the macro | Send the report: it is a bug in the macro. |
