# Changelog

## 0.7.7 (Unreleased)

### Game and interface

- Open the New Year gift link in a signed-in browser. The browser and Telegram share one reward per account.
- Show truce durations beside a clock on rounded Foreign Ministry cards.
- Offer a direct link and a copyable friend request when Telegram cannot open automatically or the player retries an invitation after a missing draft.
- Show the defender’s rank beside the portrait and group seven reward icons in the PC-style scouting panel.
- Move a completed harvester and its crystal field together without restarting production. New bot layouts can move the pair too.
- Correct Russian and English mission objectives, equipment names and upgrade descriptions. Show resource names and quest prompts in the selected language.
- Follow the same territory outline in scouting and deployment for players and bots, including concave borders and isolated shore fragments. Occupied land stays highlighted.
- Return 50%, 80% or 100% of each lost resource for one, two or three stars in a counterattack. Show the earned share during battle and the amounts recovered on the result screen.
- Show snow on visited bases when the visitor has Snow map enabled. Keep the three-star crate visible beside the loot until the player leaves the battle result.
- Show the supply crate prize and coins in separate medallions on a sand camouflage panel. Display the item count even for a single prize.
- Center the truce warning and surrender question above their buttons.
- Vary the wait after each bot raid from 24 to 28 hours. The 16-hour wait after a human attack is unchanged.
- Count resource and recipe objectives correctly at 99. Resume the snowy PvP tutorial on devices with an 8192-pixel texture limit.
- Use the same campaign scripts and raid clock in the client and API. Derive firing delays from the selected animation and facing.
- Preserve placement drafts and pending actions during reconnects. Handle energy rejections in every supported language.
- Verify cached browser files before offline play and keep the previous version usable after an interrupted update.

### Saved progress and rewards

- Recognize earlier campaign wins when a completion flag is missing. Keep the next mission open without paying the first victory reward twice.
- Count only crafted materials from the laboratory and mercenary laboratory toward Legendary chemist. Keep existing progress.
- Count only iron toward iron collection objectives, including when a shift also awards other resources or an older save restores its collection history.
- Set iridium chances to 2% for the first two shifts and 3% for the last two. Shifts already started keep their original chances.
- Set campaign destruction rewards for the cannon, Foreign Ministry and hospital to 4, 15 and 15 XP. Current maps and PvP payouts are unchanged.
- Pay construction coins and experience once when the building is completed. Falling icons show the amounts received. Previously credited rewards stay in the wallet.
- Grant the full quantity the first time a player receives an item.
- Show only earned XP on the campaign victory screen. Update the XP counter immediately on level-up, even while drops are still moving.
- Validate direct material purchases at the price paid even after a recipe or exchange rate changes.
- Preserve purchase prices, production, training, research, treatment and repair terms when the balance changes. Keep the original construction timer, refund rules and completion rewards for paid sites.
- Keep earned achievement tiers, partial energy recharge, collection deadlines and obstacle rewards. Retain the energy costs and payouts of missions already in progress.
- Preserve PvP loot, revenge deadlines, purchased truce durations, active league thresholds, weekly rewards and daily tasks. Keep the New Year gift amount agreed at reservation. Refresh bot generation settings without replenishing spent gold.

### Configuration and upgrades

- Share game rules and save formats between the client and API. Keep the economy, progression, units, PvP settings, events, languages and identity rules in validated catalogs.
- Assemble the original scene from ordered snapshots, map geometry and mission scripts. Store movement blockers as rectangles. Preserve the scene identity used by existing saves.
- Track atlas regions, animation timelines, selected interface layouts and backgrounds. Read only images, fonts and audio from the IPA during normal imports. Reuse verified prepared files on subsequent builds and preserve the last working package on import failure.
- Validate the browser client, offline bundle, API, map and balance together. Check saved orders and incompatible raids before installing an update, including on an unchanged map. Preview terrain migrations on a restored database.
- Check every configured catalog row in the shared library that generates the balance data. A clean client test build no longer depends on a stale file from an earlier build.

## 0.7.6

### Base and interface

- Load the PC HUD and quest artwork automatically from `assets/ok-hud/`. Keep the small unread mark looping on daily and story quests while selecting buildings and obstacles. Use the winter view of Sandy Cape on the sign-in screen.
- Enable snow by default on the home base and in PvP, including deployment and replays. Snow turns off at midnight on March 1, 2027, Moscow time. Players can turn it back on in Map settings. Follow the original shoreline and map edges on partially transparent terrain tiles. Campaign maps and social visits keep their normal terrain.
- Open the New Year link in Telegram at level 10 or higher through January 15, 2027, Moscow time. Receive 100 banknotes automatically on the base once per account.
- On test servers, use Map settings to send your own base a New Year postcard with 100 banknotes. The light rotates behind a high-resolution badge. Close it before testing the next gift.
- Switch directly between cancelling and speeding up a resource order in the slide-up confirmation panel. Each action still needs its own confirmation.
- Sweep the pointer or a finger across dropped resources, experience, materials, research and Academy upgrades to collect them. Fast swipes can collect several drops.
- Show the territory boundary when placing a trained, manufactured or stored squad. Clear each of two overlapping scenery pairs in one pass.
- Hide the Hyena and ST-105 ability badges in both Research Centre views.
- Confirm the duration and price of a Ministry truce before buying it. Activate the truce separately from inventory.
- Tap your insignia to see the rank title and grade in a compact window sized to the rank title. Tapping the map or another control closes it and passes the tap through. Tap the radio on the host’s portrait to see friend and league details. Both windows preserve the original frame corners. Eligible league visits offer a friend request draft in Telegram.
- Group fullscreen and zoom under Screen, idle markers and icon size under Map, and the battle interface switch under Battle. The Sound tab now shares the in-game music and effects switches.

### Balance

- Halve the coin cost of new treatments for Zombies, Fast Zombies and Sergeant Skalov. Keep treatment times and previously paid orders unchanged.
- Give every Silver player one full energy can starting with the open week. Completed weeks keep their scheduled prizes.

### Battles

- Use the original five-slot PC deployment panel in campaigns and PvP with the PC artwork installed. Anchor the larger panel to the bottom edge and highlight pressed buttons. Hover or hold a card for 450 ms on a touchscreen to see upgraded stats. The compact card lists both active abilities and shows maximum range. Page through reserves and reset the formation without leaving the map. Scripted training keeps its original controls.
- Allow sweeps over raid drops while waiting for the server and during the final attack animation. Keep the default settings handle clear of the raid loot panel.
- Show both stored energy cans side by side in campaign battles and PvP, with the remaining count and actual refill for each. Confirm banknote purchases separately.
- Inspect troops, buildings and fortifications during a Hyena maneuver without losing the free move. Draw firing limits and artillery blind zones above buildings. Reserve the Q shortcut for mission objectives.
- Highlight heavily obscured machine guns and cannons in red in both interfaces during PvP and its replays. Remove green turret outlines from bases and visits.

### PvP

- Show enemy territory during scouting. Place maximum glory under the opponent’s name, show the three resources on one rounded panel and centre the level in the PC badge. Keep the change fee next to the coin and enlarge controls on short screens. Use the framed binoculars beside Fight to review the same opponent without losing the formation. Confirm before changing opponents with squads already placed.
- Earn a supply crate for three three-star PvP wins, including revenge attacks. Track the three glory emblems below the loot list in deployment and battle. Keep the loot panel steady while selecting or placing troops. Carry partial progress across days and grant at most one crate per Moscow day. Each crate contains coins and one random reward. Opening the crate shows the credited coin amount under the item name and a quantity for stacks.
- Reduce glory stakes for automated raids on players. Scale the stake with base strength even for bases that reached the previous cap. Show a plus sign for gains in defence history.
- Raise bot gold capacity by 25% and expand the pool from 576 to 720 bases. Each level gains one base per difficulty tier based on a distinct player layout. Use a larger nickname dictionary. Scale the minimum land area by level and difficulty, restore vegetation on unused plots and keep the HQ landing buffer independent of ownership.
- Give new PvP battles an equal chance of using G15 or a spatial model that guides its opening defence. Automated attackers independently draw Evo18 or a spatial opening. Battles already in progress keep their original AI.
- Fix PvP raids that could stop when a volley destroyed headquarters and a Hyena still had a free maneuver. In automated raids, free Hyena moves and skips now count only toward the overall replay limit. Bots reserve space for the entire maneuver queue and the defence reply before committing a volley.

## 0.7.5 (23 Dec 2026)

- Restore banknotes, full energy and the level-up screen when regaining a level after the XP curve change. Credit missed banknotes and one full energy can per missed refill during the upgrade.
- Show eight items per inventory page in two rows of four. Use the side arrows to reach extra items.
- Add energy cans to weekly league rewards. Bronze awards one small can to the top 50. Silver awards one full can to the top 50 and one small can from place 51. Every Gold player receives three full cans.
- Use stored energy cans in Inventory. Small cans restore up to 30 energy. Full cans restore the entire bar. At full energy, both stay in the inventory.
- Return to Telegram sign-in on the website and retire the VK integration.
- Outline cannons and machine guns in the new interface only when more than half of the weapon is hidden. Defending turrets are red in combat and replays.
- Reserve a quarter of raid gold each for headquarters, harvesters and warehouses. Other buildings share the remaining quarter and any unclaimed shares. Existing raids retain their loot.
- Allow each Hyena to maneuver after firing, including against a building or a surviving squad. Its firing range stays visible while choosing a move. The move remains optional and costs no extra energy. Battles already underway keep the old trigger.
- Give Evo18 raid bots a trained policy for moving each Hyena after a volley. Search and play use the same policy, and replays identify the attacker revision.
- Draw health bars, damage indicators and unit labels behind the upper HUD during combat and replays.

## 0.7.4 (22 Dec 2026)

### Interface

- Click or tap your name in the home HUD to rename your base. Hover highlights the letters. Friends shows your base code again.
- Tap the floating ZZZ badge above an idle building to open production. It follows the collection badge size and motion. Turn badges off under Settings → Display.
- Open the game directly inside Telegram or VK. On the website, Play shows the available sign-in options. Link VK and Telegram in Settings with confirmation from the existing account. Sign in with the method you want to keep before removing the other one.
- Use truce items from the inventory after building the Foreign Ministry. New league squads wait in the inventory until you confirm their position on the base.
- Check a squad’s name, combat stats and abilities before placing it from the inventory. Unit cards in production, research and the Academy use the same ability icons.
- Tap an inventory material to see its Academy description. Inactive page arrows stay grey. Pressing the close button highlights only the button.

### Balance

- The SA-1000 now fires from three tiles away. A dashed yellow square marks its two-tile blind zone at home, on visits and in battle. Existing battles and replays keep their original rules.
- Reduce the Hyena’s population cost from 12 to 8 and the ST-105’s from 16 to 13. Academy discounts bring them to 6 and 10 respectively.
- Allocate 15% of raid gold to headquarters, 15% to harvesters together and the rest to other eligible buildings. Keep the same total gold pool.
- In new battles, each Hyena that helps destroy an enemy squad can move up to two tiles or skip in turn. The enemy replies once after all maneuvers.
- The ST-105 aims through the centre first. If that shot would miss a second target behind a large building, the tank can adjust its aim by up to 22.5° through the building. Each tank in a volley selects one secondary target before firing. That target takes half the current attack rounded up. The preview shows the combined damage to each target.

### Profiles and saves

- Require each new profile event to have a unique name and a retention rule. Keep existing saves and one-time refunds readable without issuing them again.
- Preserve unfamiliar event types and report them in server logs and the read-only profile event inventory.
- Retire the v1 archive commands and the one-time hospital and land payouts. Apply outstanding profile corrections once when installing a compatible content pack.

### PvP

- Raid bots account for the SA-1000 blind zone during deployment and combat. They also consider ST-105 piercing damage. After a kill, automated raiders choose whether to move each eligible Hyena. The replay shows each decision before the defender replies.
- Give attacking PvP bots unlimited energy during simulated raids. On their last combat command they keep earned stars or surrender. Players still spend energy as usual.
- Award 15 XP for destroying a hospital or Foreign Ministry and 4 XP for a cannon in PvP.
- Keep classic targeting frames visible around hospitals and Foreign Ministries. Show the dotted building outline during deployment and replays when desktop markers are off.

## 0.7.3 (22 Dec 2026)

### Combat Missions and replays

- Show recorded revenge battles to both sides. Link the attacker's counterattack to the original defence.
- Allow up to 30 turns for a quick win and up to 10 deployed squads for a small-force victory. A claimed Combat Mission counts once toward the quest achievement, including automatic claims.

### Interface and controls

- Limit the New battle interface switch to battle markers and range lines. Keep hit effects, damage forecasts, deployment previews, the home base and the top panel consistent in both modes.
- Smooth squad outlines behind scenery. Accept taps in the spaces between soldiers on the base when no visible sprite owns the point.
- Align oil, iron, experience, opponent levels and raid inventory icons. Keep the resume button clear of the top panel and highlight Recharge while pressed.
- Retain the original resolution of seven training and factory markers.
- Draw the tractor behind the obstacle during clearing.

### Server, saves and performance

- Limit delivery retries in the Telegram polling fallback so a failed message cannot indefinitely delay other login codes.
- Resolve orders, speedups, cancellations and treatment timers through the same indexed receipts for existing and new saves. Limit account lock waits and refresh the profile when a lost command reply is followed by a busy retry.
- Keep browser timers in sync during loading and delayed responses. Offer to resume paused battles from Combat Missions and wait for the player to dismiss a battle error before retrying a timeout.
- Exclude leftover files from the browser release ID and the service worker's download list.
- Rank nearby opponents in one fallback query. Check the saved profile version before replaying a command response. Match casualties to deployments once and skip the reward journal scan on unchanged frames.
- Read deployed garrisons without fetching the separate action journal when the saved battle matches.
- Prepare the next opponent from the committed search data and skip prefetching when the database pool is busy. Recheck a prepared bot after locking its wallet and discard stale offers.
- Postpone redundant presence checks after acknowledged commands. Keep idle polling and immediate checks on reconnect.
- Automatically compress completed PvP replay steps after 24 hours. Defer oversized recordings for seven days. Keep playback and reporting available across both storage formats and provide tools for rollback and private offline copies.
- Move online profiles to a single v2 format during maintenance. Include bots and active battles in the migration, verify saved gameplay data and allow rollback before new writes.
- Keep live order and ownership evidence, campaign wins, recovery timestamps and recent actions in the profile. Write older events to separate blocks and refresh the browser snapshot when the checkpoint changes.
- Avoid repeating full profile checks when claiming a Combat Mission or recording progress after a regular raid. Report request stages, latency, memory and profile cache activity once a minute.
- Skip rendering territory borders behind the opaque part of the shop while keeping visible map animations running.

## 0.7.2 (21 Dec 2026)

### Combat Missions and raids

- Unlock Combat Missions at level 5. Complete any two of three objectives in raids or revenge battles for the displayed rewards. A new mission arrives at midnight Moscow time, with room for two. A ready reward replaces the new mission alert.
- Compare player levels at deployment for victories over higher-level opponents, even when the attacker gains a level during combat.
- Keep the home garrison available while its owner fights elsewhere. Only one attacker can engage a human base at a time. Different players can fight independent copies of the same bot.
- Give Sergeant Skalov on new and existing bot bases the league reward’s extra damage and range. The campaign version retains his original stats.
- Use the same Russian label for revenge in the Foreign Ministry and Defences. Correct the training and laboratory introductions.
- Add reports for returning players and Combat Mission participation.

### Production and recovery

- Increase Academy time savings on new factory orders and repairs to 10 minutes for the Hyena, 20 minutes for the Hammer and one hour for the SA-1000.
- Show how much fuel or iron fits and how much the player would lose by collecting a partial delivery. Cancelling leaves the order ready. Mark insufficient depot or tent space in red and offer a shop shortcut when another building is allowed.
- Split collected resources into smaller pickups in both interface modes. Collect them by pointing, tapping, opening a panel or waiting for automatic pickup.
- Use optional Flash panels for construction, extraction, training, crafting, upgrades, research and recovery. Keep the job and countdown visible when confirming a paid speedup or cancellation. Show the banknote price even when it is zero.
- Show the squad, time and costs before starting treatment. Scale recovery markers and countdowns with the map timer setting. Add a shortcut back to battle on deployed squads.

### Battles and maps

- Tap an enemy to preview total damage and turn available shooters towards it. Tap again to fire. Without a selected squad, all eligible squads fire together. Keep the approach arrows for melee attacks.
- Show predicted damage beside current HP and on the rounded, segmented health bar. Show actual damage in orange. Keep structures dimmed until the last shot ends or ruins appear.
- Mark attackable targets with an inner red ring. Keep the ring visible over the sand around machine guns and cannons. A pulsing lime highlight replaces it when the volley will turn infantry into zombies. Use blue rings for allies and visited bases.
- Add Flash range and territory borders, a lime route and destination dot, and a brighter landing area. Preview the squad at the cursor and on valid tiles. Play optional Flash hit effects at 24 fps and synchronise group impacts. Turning off New interface restores mobile markers and hit effects.
- Select objects with a click at home, on visits and in replays. Use the Move tool to relocate squads. Outline obscured troops and highlight placement conflicts, barriers, obstacles, construction sites and repairable ruins.
- Add optional campaign greenery and pan to a selected mission before opening its briefing. Dragging interrupts the move. Align terrain tiles at fractional zoom to prevent black seams in battle.

### Quests and interface

- Wait for opening dialogue before showing a quest. Animate unread and completed objectives and reduce empty space on the completion screen. The optional Flash HUD adds larger quest text, short separators, a Show button, animated counters and adjustable panel size.
- Use sharper Flash artwork for ranks, abilities, materials, upgrades, quests, resource costs, unit stats and shop tabs where available. Animate production and recovery markers. Fade in unit and building details and brighten the deployment card under the pointer.
- Show component descriptions on tap and prices before purchase. Clarify disbanding, surrender, truce and energy confirmations. Align purchase amounts with their icons and add a pulsing prompt to dismiss receipts.
- Group browser settings into Screen, Map, Battle and Sound. Remember the gear position and allow players to disable camera movement to offscreen casualties. Fade music during fanfares without restarting the track.

## 0.7.1 (19 Dec 2026)

- Mute enemy voice lines in combat while retaining weapon sounds.
- Show the attacker's upgraded unit models throughout defence replays, including after seeking. Recover missing models in supported older replays using the recorded stats and historical upgrade rules.
- Restore 576 PvP bots with four opponents per difficulty tier at each level. New and refreshed bases start with full gold reserves.

## 0.7.0 (18 Dec 2026)

### Raids, truces and leagues

- Allow attacks on online bases. Losing a defence grants eight hours of protection, even without a Foreign Ministry. Keep a longer truce if one is already active.
- Build the Foreign Ministry with the Flash pack to check protection, buy truces lasting 2, 18, 24 or 48 hours and use them immediately or later. Each truce extends any remaining protection. Ask for confirmation before starting an ordinary attack that would end it.
- Show the last 50 defence reports. Replay recorded battles, inspect units and buildings, pause, step through turns with the mission arrows and switch between 1×, 2× and 4× speed. Use the original rounded button frames and click sounds. Keep unavailable revenge buttons visible and disabled.
- Start one free counterattack within 16 hours of losing resources. A win against the invader’s pre-attack base restores the losses without charging the invader. Counterattacks preserve protection, award no Glory Points and cannot trigger another counterattack.
- Expand upper-tier league rewards to places 1–50. The lower tier starts at 51. Bronze, Silver and Gold require 2,000, 6,000 and 10,000 weekly Glory Points respectively.
- Add an optional three-way PvP defence trial with G15, Mini Siege and G2 for both player and bot bases. Ongoing battles keep their original defender.
- Register Evo18-P3-V9 for local test attacks and optional scheduled raids. Scheduled bots skip new, inactive and protected accounts. They wait at least 16 hours after a player attack and 24 hours after a bot attack.
- Give each level from 5 through 40 two opponents per difficulty tier. Retain the profiles and battle history of retired opponents.
- Give generated opponents a chance to build mercenary tents, warehouses and laboratories. With the Flash pack they can add a Foreign Ministry, hospital, medicine crates, gun turrets and connected fence sections along defensive lines.

### Field hospital and production

- Keep the Flash field hospital on the base once placed. After construction, each operational training ground adds one infantry treatment slot and each operational factory adds one vehicle repair slot. Production continues independently and ready recruits stay in their buildings.
- Fill free slots with grey portraits of wounded units, shortest treatment first. Align both rows of cards and show a red countdown until each untreated unit is lost. Tap the resource price to begin treatment, then check the remaining time or pay for a speedup without closing the window.
- Open a busy hospital or a protected Foreign Ministry on the first tap. Show the selection ring and timer without an extra name or health bar. Tap an idle building again to enter.
- Show the longest remaining treatment or repair time above the hospital. Open it from the toolbar, a patient or their timer. Keep the patient selected for movement after closing the window.
- Count completed treatments and repairs toward the War Machine achievement. Identify units on production timers and display hours and minutes together for training and recovery.
- Open the Research Center overview when a unit’s prerequisites are missing. Fit Academy bonuses and large resource shortfalls inside their dialogs. Translate the new shop, production, research and hospital controls into English.

### Base and combat

- Confirm the exact gold and banknote amounts before buying land. Ask again if the price changes.
- Increase cannon range from three to four cells and regular zombie speed from two to three in new battles. Preserve existing battles. Restore early cannon access for 20 banknotes and hide early access offers without a positive price.
- Let infantry and vehicles cross or stop on supplies and latrines. Fence sections and barbed wire still block movement. Show fencing after barbed wire in Defence and preview connections to both types at the proposed location.
- Keep the base animated and timers running behind dialogs. Use S or Space to skip a turn. Enter still starts combat after deployment.
- Play consecutive cannon and machine gun shots during the building click cooldown. Play casualty sounds for both armies independently of radio chatter and skip wound lines on lethal hits.

### Optional Flash resources

- Import verified local Flash libraries through [pc-cache.toml](pc-cache.toml). Use the desktop base map and align its shoreline with the existing collision grid. Exclude water from PvP landing highlights. Expand the campaign map with desktop terrain and sea while retaining all 15 missions.
- Add rotating medical crates and oil barrels, connected fences, cannon towers and the obstacle clearing tractor. Use the original machine gun towers and rubble on both sides. Share matching ruins across 3×3 buildings.
- Rotate headquarters, tents, warehouses, training grounds, vehicle factories, oil derricks and mines through four directions. Align working layers with idle buildings and keep production running in the rotation preview. Rotate harvesters on their deposits with separate vehicle and worker animations.
- Play the full tent flag animation. Animate hospital flags independently of the staff and preserve the hospital’s proportions in the shop.
- Mark your own units and buildings with green rings, allies and visited bases with yellow rings, and selected enemies and targets in range with red rings. Widen animated rings around towers. Show directional knives above the original red melee tiles.
- Use the original hospital, laboratory and Foreign Ministry portraits on victory and defeat screens. Show enemy models for gun turrets, factories and crystal fields.

### Browser, performance and tools

- Distinguish runtime errors from startup errors in the browser menu. Store a session marker in the tab to show a one-time notice after an interrupted game.
- Omit replaced IPA textures from web downloads, skip sprites fully hidden behind opaque dialog panels and grow the texture cache beyond 96 MiB when needed.
- Add a pack migration for online profiles that grants recovery compensation once when introducing the hospital.
- Extend raid training with continuous evaluation, comparisons of alternative moves and replay checks. Add reports for raid activity and player retention, plus a preview tool for Telegram surveys.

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
