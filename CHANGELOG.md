# Changelog

## Unreleased

- Add an optional three-way PvP defence trial with G15, Mini Siege and G2 for both player and bot bases. Ongoing battles keep their original defender.

## 0.6.0 (15 Dec 2026)

### Gameplay and presentation

- Keep the Academy and Research Center on the base once placed. Correct the ST-105 research objective and clarify the Russian Iridium and Enemy Technology descriptions.
- Ask for confirmation before surrendering. Keep local raid placements across settings updates and explain rejected moves.
- Preserve attack cues across long frames, allow later shots to restart and reduce repeated work when zooming.
- Draw animated dialogue and deployment previews directly. In WebGL, reuse the mission terrain while the camera is stationary and refresh it after zooming, panning or resizing.
- Request fullscreen from the Telegram Play link and Mini App, respect host insets and expand the view when fullscreen is unavailable.
- Add G2 to the three-way PvP defence trial for player and bot bases. Keep the assigned defender for ongoing raids and report each trial separately.

### Performance and profile history

- Archive older profile actions automatically on production, with a read-only preview and a way to restore history while keeping later progress. New installations opt in through the API service configuration.
- Reduce work when opening missions, advancing dialogue and starting combat. Check the active mission and new receipts for routine transitions, keep full checks for rewards and battle results, and save incremental campaign progress when base entities are unchanged.
- Cache large player profiles between actions and skip duplicate profile reads during campaign turns. Decode saved actions directly into journal blocks and prepare login responses off the async workers.
- Report profile decoding and response times in `Server-Timing`. Log slow profile and action requests by category without recording player identifiers.

### AI training

- Train raid attackers and defenders from settled games, compare alternative moves on the same starts and evaluate each candidate against its parent on held-out maps.

## 0.5.0 (15 Dec 2026)

### Battles and opponents

- Preview campaign deployments locally, submit them together on battle start and save intermediate combat turns incrementally.
- Count a raid with earned stars as a win even if the last attacker dies. Show a converted zombie before it falls to immediate return fire.
- Give gifted Sergeant Skalov one extra point of attack and range. Keep scripted mission units unchanged.
- Zombies and Fast Zombies convert enemy infantry into temporary allies for the current battle. Commandos become Fast Zombies. Use `pvp_smoke.py --grant-zombies ACCOUNT` to test both types together on a local server.
- Expand the bot pool to 576 bases with four opponents per difficulty tier at each level. Group some of each bot's tents, warehouses, oil derricks and mines in short rows. Extend wire defences along the edges of the base and group decorations near related buildings. Exclude decorations from raid destruction percentages and stars.

### Base and progression

- Reserve wounded squads’ cells until recovery, dismissal or expiry. Keep older bases with existing overlaps loadable.
- Add Mercenary Tents and Warehouses (50 banknotes each, five of each) and a Mercenary Laboratory (500 banknotes, one) to the Bank. Align their cards with the left edge of the other shop tabs.
- Halve vehicle production costs and times. Charge 70% of the current training cost for ordinary recovery, with separate coin prices and timers for five unique units. Preserve jobs already in progress.
- Keep the original XP thresholds through level 10. Scale later XP steps exponentially, up to five times the old cost for level 40. Recalculate existing levels from saved XP and retain earlier rewards and buildings.

### Interface and browser updates

- Scale ready-to-collect markers with the icon size setting and keep three-digit army counts at the standard HUD font size.
- Check the loaded web build before processing gameplay requests. Refresh incompatible tabs after five seconds, resume the signed-in game, allow compatible updates to wait and offer dialog previews on test stands.

## 0.4.0 (13 Dec 2026)

### PvP and leagues

- Preview deployment locally and submit the full placement when starting a raid. Optionally clear unit selection after a successful move or attack.
- Allow one revenge raid in response to a regular raid. Revenge raids cannot trigger further revenge.
- Record private server-side replays with deployment, committed turns, stars, both honor changes, the assigned defender and per-turn AI timings. Older raids retain their summaries.
- Add an optional bot-base pilot for Mini Siege and a three-way trial on both bot and player bases. The trial gives rules, Mini Siege and Mix v4 equal chances, keeps the assignment for the whole raid and reports results separately by base type.
- Alternate the gold league top-ten bonus between Fast Zombie and Sergeant Skalov each week. Keep the current trophy thresholds.
- Replace a duplicate Sergeant Skalov league prize with Mercenary Troopers and 25 additional banknotes.
- Base a raid's glory on the ready defending army's health, attack, range, speed and applicable upgrades as well as the level difference. A developed base with a depleted garrison offers a smaller reward.
- Vary obstacle clearance on each bot's purchased land. Some level 8–40 garrisons gain a single mercenary, Zombie, Fast Zombie or Skalov.

### Web and Telegram

- Start online play with one **Играть** button. Remove local browser profiles and save import and export.
- Sign in automatically in the Telegram Mini App. In a regular browser, open Telegram and enter the code in a dedicated form. Open the game immediately after sign-in.
- Edit nicknames inline in Friends. Show the multiplayer ID, game-file downloads and web app installation in Settings.
- Use the original menu artwork and click sound. Frame the welcome screen’s community icons with the settings sprite and remove the help dialog.
- Open the game, community chat and friend management from the bot’s welcome photo. Link to the browser game and show copyable base codes on player cards.
- Receive Telegram updates through polling and support proxy or SSH tunnel connections to the Bot API.

### Battle and base

- Restore squad shadows for south-facing Assault Infantry attacks at all three upgrade levels.
- Use the original friendly and enemy artwork for the corresponding battle summary rows.
- Play the map settings click sound only when the button is activated.
- Show the actual squad and upgrade model in battle results, including Sergeant Skalov. Show the defeat screen after surrender and return to base when the player closes it.
- Add an off-by-default map toolbar switch for persistent health bars above wounded units and buildings on both sides.
- Highlight the mission marker directly beneath its campaign callout and use the same deployment portrait size for clicks and drags.
- Increase standard tent capacity from 12 to 15.
- Tap a wounded squad’s timer to restore that squad with a matching finished training order. Keep ready orders in their buildings until used. Add a separate unit-timer switch and prioritize tapping a wound over a land expansion under its marker.
- Keep placing mercenaries, fuel barrels, ammunition and portable toilets after purchase, list the sniper directly after scouts during deployment, and ask for confirmation before spending banknotes on battle energy.
- Raise 3% and 4% destruction drops for Iridium and Enemy Technology to 4.5% and 6%, respectively, in campaign battles and raids.
- Widen the factory and camp iron counter, scale windows for QHD screens, and open home and visited bases farther out on phones. Show days from 24 hours in active base countdowns, including research and the selected object’s status. Keep both timer switches on one line.

### Performance and recovery

- Reduce PvP stalls with smaller profile writes, combat simulation outside database locks, shared opponent projections and incremental battle rendering.
- Keep live raid progress separate from the profile checkpoint, prepare the next opponent before a switch and recover lost command replies without repeating committed actions.
- Verify that the browser runtime matches the WebAssembly build and retry stale downloads before launching the game.
- Speed up raid turn validation by sharing index keys across journal entries and reusing map geometry. The PvP API reports separate timings for turn preparation, command execution and profile validation.

### Development and AI training

- Keep browser PvP sessions separate across local ports and preserve the favicon and start screen in linked worktree builds.
- Restore the local multiplayer test banknote floor.
- Add three levels of native AI puzzles for both sides, with in-game exercise deadlines, exact first-move and category scores, full headquarters raids, and elimination arenas. A local formation editor opens playable copies. Crossfire and opposition drills include scripted approaches. Automatic opening moves now animate when the board opens. The editor supports buildings. Attackers can practise exploiting an open approach to headquarters and choosing a target when the guard responds.
- Compare defensive openings against fixed attackers, including one trained on raid replays. Train attack and defence in alternating generations and evaluate candidates on paired raids.
- Move the game into the client Cargo package and organize the API, AI tools, web tests and replay tools by area.

## 0.3.0 (28 Nov 2026)

### Multiplayer and battles

- Add asynchronous PvP with Telegram sign-in, server saves, base visits, friends, defence reports and revenge raids.
- Use the full base map for PvP. Support drag placement and inspection of squads and buildings. Preserve defender upgrades, artwork and construction stages.
- Add persistent opponents for levels 5–40 with varied garrisons, protected headquarters and defended harvesters. Give nearby human opponents priority and keep bots out of league standings.
- Add weekly leagues with pinned reward rules, payout history and military ranks. Show defence results and loot collected against the available pool.
- Improve the garrison's first response to dense landings, its use of armoured screens and independent tank attacks, and its choice between focus fire and covered retreats.
- Restore the original collision rules for movement and charges, ranged fire through buildings, and complete vehicle actions and death animations.

### Base and balance

- Add recoverable campaign and attacking PvP casualties. Start treatment within 24 hours and use a free camp or factory. Keep defence casualties inside the raid.
- Add Sergeant Skalov, Zombie and Fast Zombie to the single-player shop with selectable placement and updated portraits. Increase both Hyena variants' base range to four tiles.
- Rebalance production yields, storage, training prices, energy regeneration and opponent search fees. Move-and-attack abilities cost one energy.
- Halve plot prices, compensate previously purchased plots, allow up to three harvesters and add a second Research Center.
- Allow cancelling unfinished construction and production jobs, including training and Academy upgrades, with a 50% refund of paid inputs.

### Interface and performance

- Add building timer visibility, map timer sizing and master volume controls. Show wounded and recovering units with distinct timers.
- Reduce render work for busy bases and avoid rebuilding map artwork every second. Speed up PvP profile reads and raid writes with compact updates and indexed data.
- Keep the battlefield visible during turn confirmation and preserve campaign and raid progress when returning to the base.
- Improve Academy, training, loot and army-limit displays. Restore the solo miner animation and link in-game support to Telegram.

## 0.2.2 (19 Nov 2026)

### Bugfixes

- Fill the academy progress bar to the end at 100%.
- Center milestone upgrade cards and align dashed dependency arrows and round turn markers.
- Keep academy branches aligned across columns and show cost reductions before training time changes.
- Keep long training effects within their cards and correct the branch order for scouts, Hyena and ST-105.
- Align single-line material names on laboratory cards.
- Keep text crisp when scrollable panels switch between stationary and moving.
- Start the web client on browsers that disallow synchronous WebAssembly instantiation.

## 0.2.1 (18 Nov 2026)

### Bugfixes

- Keep the oil counter in sync with inventory after leaving a campaign mission.
- Keep the academy tree and its scroll position visible behind upgrade dialogs.

## 0.2.0 (17 Nov 2026)

### Improvements

- Check a small release-hash manifest at startup and reuse the installed page when unchanged or the server is unreachable.

### Bugfixes

- Trigger mission checkpoints along the entire movement route, including crossing a zone without stopping; widen one-cell story checkpoints into forgiving strips.
- Align battle object hitboxes with their cells, including lean render views.
- Reuse unchanged web resources across releases, avoid duplicate WASM and asset-package downloads, and retain completed files after interrupted caching.
- Repair incomplete offline caches and distinguish local resource reads from network downloads in the loader.
- Request persistent browser storage on game launch and use strict IndexedDB save durability where supported.
- Load browser saves after filesystem initialization and tolerate damaged file metadata without silently creating a new profile.
- Recover damaged or missing saves from validated backups, preserve broken files, and retain an additional session checkpoint.
- Commit browser saves and backups together, without intermediate whole-filesystem flushes.

## 0.1.2 (16 Nov 2026)

### Bugfixes

- Restore complete ambient animations and original frame rates for all unit models and buildings, including independent nested loops.
- Give map objects independent idle phases so identical squads animate asynchronously without restarting on selection or scene updates.
- Preserve complete ambient timelines when applying or changing the interface language.
- Translate the mission replay button into English and Chinese.

## 0.1.1 (15 Nov 2026)

### Improvements

- Improve league rules scrolling with smooth page settling, preloaded page artwork, and reduced rendering overhead.

### Bugfixes

- Extend the league rules panel across the full viewport width.
- Keep the campaign map and its position behind the mission briefing.
- Show the original warning dialog when starting a mission without an army.

## 0.1.0 (15 Nov 2026)

### Features

- Initial version
