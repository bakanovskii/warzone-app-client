# Changelog

## Unreleased

- Add an optional three-way PvP defence trial on bot and player bases with separate results for each base type.
- Restore squad shadows when Assault Infantry attack south at all three upgrade levels.
- Add an optional PvP setting that clears unit selection after a successful move or attack.
- Allow a revenge raid to reply to a regular raid once. Use original enemy and friendly artwork in the corresponding battle summary rows.
- Reduce PvP stalls with smaller profile writes, combat simulation outside database locks, shared opponent projections, and incremental battle rendering.
- Preview PvP deployment locally and submit the full placement when starting the raid.
- Keep live raid progress separate from the profile checkpoint, prepare the next opponent before a switch, and recover lost command replies without repeating committed actions.
- Replace the two browser game modes with one **Играть** button for online play. Remove local browser profiles and save import/export.
- Offer game-file downloads and web app installation in Settings. Use the original artwork and click sound for web menu controls.
- Sign in automatically from the Telegram Mini App. In a regular browser, open Telegram and enter the code in its own form. Open the game immediately after sign-in. Edit the nickname inline in Friends. In-game Settings shows the multiplayer player ID.
- Use the settings sprite frame for the icon-only community links on the welcome screen and remove the welcome help dialog.
- Play the map settings click sound only when the button is activated.
- Open the game, community chat and interactive friend management from the bot's caption-free welcome photo.
- Link to the browser game from the bot and show copyable base codes on player cards.

## 0.4.0 (9 Dec 2026)

### PvP and leagues

- Record private server-side replays for new PvP raids, including deployment, committed turns, stars and both honor changes. Historical results carry a summary-only status.
- Add an optional compact PvP defender for a configurable share of new bot-base raids. Add a report comparing the pilot with rule-based defence on bot bases. The private archive records the assigned defender, the AI used on each turn and its response time.
- Alternate the gold league top-ten bonus between Fast Zombie and Sergeant Skalov each week, starting with Fast Zombie after the current Skalov week. Keep the current trophy thresholds and other prizes.
- Replace a duplicate Sergeant Skalov league prize with Mercenary Troopers and 25 additional banknotes.
- Base a raid's glory on the ready defending army's health, attack, range, speed and applicable upgrades as well as the level difference. A developed base with a depleted garrison offers a smaller reward.
- Vary obstacle clearance on each bot's purchased land. Some level 8–40 garrisons gain a single mercenary, Zombie, Fast Zombie or Skalov.
- Receive Telegram updates through polling and support proxy or SSH tunnel connections to the Bot API.

### Battle and base

- Show the actual squad and upgrade model in battle results, including Sergeant Skalov. Show the defeat screen after surrender and return to base when the player closes it.
- Add an off-by-default map toolbar switch for persistent health bars above wounded units and buildings on both sides.
- Highlight the mission marker directly beneath its campaign callout and use the same deployment portrait size for clicks and drags.
- Increase standard tent capacity from 12 to 15.
- Tap a wounded squad’s timer to restore that squad with a matching finished training order. Keep ready orders in their buildings until used. Add a separate unit-timer switch and prioritize tapping a wound over a land expansion under its marker.
- Keep placing mercenaries, fuel barrels, ammunition and portable toilets after purchase, list the sniper directly after scouts during deployment, and ask for confirmation before spending banknotes on battle energy.
- Raise 3% and 4% destruction drops for Iridium and Enemy Technology to 4.5% and 6%, respectively, in campaign battles and raids.
- Widen the factory and camp iron counter, scale windows for QHD screens, and open home and visited bases farther out on phones. Show days from 24 hours in active base countdowns, including research and the selected object’s status. Keep both timer switches on one line.

### Performance and local development

- Verify that the browser runtime matches the WebAssembly build and retry stale downloads before launching the game.
- Speed up raid turn validation by sharing index keys across journal entries and reusing map geometry. The PvP API reports separate timings for turn preparation, command execution and profile validation.
- Keep browser PvP sessions separate across local ports and preserve the favicon and start screen in linked worktree builds.
- Restore the local multiplayer test banknote floor.
- Add three levels of native AI puzzles for both sides, with in-game exercise deadlines, exact first-move and category scores, full headquarters raids, and elimination arenas. A local formation editor opens playable copies. Crossfire and opposition drills include scripted approaches. Automatic opening moves now animate when the board opens. The editor supports buildings. Attackers can practise exploiting an open approach to headquarters and choosing a target when the guard responds.
- Let the native PvP arena compare defensive openings against fixed attacking policies, including one trained on raid replays.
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
