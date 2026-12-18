# Differences from Warzone 1.11.2 for iOS

This document describes the rules and presentation in 0.7.1. See the [changelog](CHANGELOG.md) for release history.

## Changes in 0.7.1

- Only friendly units play voice lines, including death cries. Weapon sounds remain audible for both armies.
- Defence replays preserve the attacker's upgraded unit models when stepping between turns. For three older asset packs, the server infers the models from the original deployment stats and historical upgrade rules.
- Each level from 5 through 40 has four bot bases per difficulty tier. New and refreshed bases start with full gold reserves.

## Changes in 0.7.0

- The hospital fills unused infantry and vehicle slots with grey portraits of eligible casualties, shortest recovery first. Both rows start in the same column. Each red timer shows how long the unit can still be saved. Tap the resource cost to start treatment and switch to the recovery timer. Buying missing resources requires a separate confirmation.
- Land purchases for gold, banknotes or a combination require confirmation. If the quote changes, the game asks again.
- Tapping a patient or their timer opens the hospital and keeps the unit selected for movement after closing the window. The building timer counts down to the last active treatment or vehicle repair. Accelerating treatment leaves the other patients visible and updates the timer. The two flags loop every 40 frames independently of the staff animations (150 frames idle, 200 at work). All three loops run at 25 fps. Training and recovery quotes include Academy discounts and display partial hours.
- Victory and defeat use the recovered Flash `_round` portraits for destroyed enemy hospitals, laboratories and Foreign Ministries. Friendly buildings do not count as enemy losses. Gun turrets, factories and crystal fields use the enemy building sprites. The shop and treatment window keep their friendly art. The base keeps animating while a dialog covers it. The renderer skips only the sprites fully covered by a verified opaque panel interior.
- Regular zombies move three cells in new battles. Previously saved battles retain the original two-cell movement. Fast zombies retain their six-cell movement. Both infantry and vehicles can cross and occupy medicine crates, fuel cans, ammunition and latrines. These objects no longer count as military targets. Wire and fences remain destructible barriers.
- Generated opponents can use the three mercenary buildings and recovered Flash buildings, including the Foreign Ministry from level 8. A reinforced section replaces part of an existing wire line, leaving the same openings for the garrison.
- The War Machine achievement counts each unit once when hospital treatment or repair finishes, including paid speedups. Discarding a casualty and automatic compensation do not count.
- Training and factory timers identify the unit. Research shortcuts from the Academy, training grounds and factory open the overview when the unit is locked. The resource dialog grows to fit all required materials.
- The base continues to animate under open panels, including production timers. S and Space skip a turn during combat. Enter starts the battle after deployment and accepts the result.
- Add an optional three-way PvP defence trial with G15, Mini Siege and G2 for both player and bot bases. Ongoing battles keep their original defender.
- Building shots bypass the five-second cooldown for building sounds. A separate channel plays up to three distinct casualty sounds on either side while radio chatter is active. Only surviving hits trigger a wound line. Identical shots or death clips within 100 ms play once.
- With the Flash pack, bases and battles use pulsing desktop rings for selected units and buildings. Own objects use green, allies and visited bases use yellow, and enemy targets use red. Red rings also mark reachable targets before a squad is selected. Melee attacks show a desktop knife above each original red direction tile. Each blade points towards the victim. Movement, range and placement rules are unchanged.
- The [optional Flash pack](pc-cache.toml) aligns the desktop shoreline with the mobile collision grid under the original fog. Green PvP landing highlights exclude water. Existing base layouts keep their coordinates. Medical crates rotate four ways, cost 2,500 coins and follow the oil barrel limits. They have no healing effect.
- With the Flash pack, tents and warehouses, including mercenary variants, rotate four ways. Both sides use desktop building art and rubble. Tent flags play all 40 frames of the nested Flash clip at 30 fps, keeping the mobile loop duration. The warehouse shows the same construction frame during both build stages. Prices, timers, health and footprints still follow the mobile rules.
- The same pack adds four views of headquarters, training grounds, vehicle factories, oil derricks and mines. The headquarters flag loops independently of the crew. Mines use the iron conveyor while working. Northern tap areas for the training grounds and oil derrick are approximations based on the desktop artwork. The combined pack corrects the working layers on derricks, factories, mines, laboratories, the Academy and the Research Center without moving the base sprites.
- The cannon uses the artillery shot, has 7 health, deals 4 damage at range 4 in new battles (3 in older saves) and uses 80% of the machine gun limit rounded down. Its build times follow the machine gun schedule. Early access costs 20 banknotes per cannon slot. The build price still applies.
- The fence costs 300 coins, 25 fuel and 2 iron per section and has 25 health. The first five sections unlock at level 7. The mobile limits apply from level 16. The shop shows two connected sections, and each purchase places one. The placement preview uses the new location. Fence sections connect to barbed wire on the base, during visits and in raids.
- Machine gun towers use the Flash models and rubble on both sides with the mobile firing effect, shot timing and combat stats.
- The Flash pack adds one 4×4 field hospital from level 1. It costs 500 coins and 50 fuel, has 25 health and takes five minutes to build. The mobile campaign skips the desktop research requirement. Select the hospital, then tap it again at any time or use its toolbar button. The window uses the original badge and shows separate rows for infantry and vehicles. Each speed-up button shows the current price.
- Harvesters rotate on their deposits in the Flash pack. Each direction has a parked vehicle, a moving vehicle and a worker loop. The Academy, Research Center and Laboratory share the training ground rubble at the same footprint size. The obstacle clearing tractor uses the Flash artwork with the original 142 frames at 30 fps.

## Changes in 0.6.0

- The Academy and Research Center become permanent when placed. Players can still move them.
- Quest 129 uses research 10005 and three ST-105 tanks (2011). The Russian iOS exercise names the ST-104 in error. The client also clarifies where to find Iridium and Enemy Technology.
- Surrender asks a short yes/no question. Local deployment edits survive sound and timer changes.
- The mixer combines duplicate shots within 100 ms and lets a later shot restart the same clip. The iOS mixer can reserve a channel even when the duplicate is inaudible.

## Changes in 0.5.0

- A mandatory browser update blocks commands and reloads the game after five seconds. The client resumes the server profile in the same tab. Local placements are restored only for the same account, mission and revision when they still validate. Compatible updates can be postponed. A stale cached page offers a manual retry instead of reloading repeatedly.
- Level 1–10 XP thresholds stay unchanged. For each destination level L above 10, multiply the original step cost by `5^((L - 10) / 30)` and round to the nearest whole XP. Sum these rounded costs to get the cumulative threshold. Level 40 requires 602,536 XP, including 80,000 for the last step. On first load existing profiles retain their XP, buildings, earlier rewards and unlocked maximum energy. Reaching a previous level again gives no second reward.
- Factories charge half the original resource costs and take half the time to train vehicles. Academy timer reductions are halved too. Orders already paid for keep their terms.
- When the last attacking squad falls, one or more stars still win a PvP raid. Zero stars mean defeat. Explicit surrender remains a loss.
- Wounded squads reserve their home cells during the recovery window, including before treatment starts. Existing overlaps in older saves can be resolved by moving or recovering the squad.
- The Bank offers five Mercenary Tents and five Mercenary Warehouses for 50 banknotes each and one Mercenary Laboratory for 500. These limits are independent of level and ordinary building counts. Each has the same functions as its regular counterpart.
- Gifted Sergeant Skalov has 2 attack and 3 range in new battles. Story characters and offline shop purchases retain their original stats.
- Both zombie types have the “Zombie” ability. A hit kills enemy infantry and raises an ally on the victim’s cell until the battle ends. Commandos, including mercenary Commandos, become Fast Zombies. Other infantry become regular Zombies. Vehicles and zombies take ordinary damage. Converted squads never join a base roster. A replacement appears on the field even if it dies to return fire in the same turn.
- Campaign missions and the tutorial use the same local deployment preview as raids. The server validates all placements together when the player starts the battle. Individual combat commands still resolve on the server.
- Generated opponents sometimes place tents, warehouses, oil derricks and mines next to buildings of the same type and orientation. They leave lanes for the garrison, place long runs of wire along the dry perimeter and group props by building type. Decorations contribute nothing to raid destruction or stars.

## December 2026 update

| Behaviour | Warzone 1.11.2 for iOS | Version 0.7.1 |
| --- | --- | --- |
| South-facing Assault Infantry attacks | Five attack atlases include a trailing space in the south-facing shadow symbol name. | The artwork pack resolves those symbols and draws all three shadows beneath the squad. |
| PvP deployment | The original deployment HUD edits the landing positions before combat. | The browser drafts the landing positions immediately. Starting the battle submits the complete draft for authoritative validation. |
| Building countdowns | `SpeedupDialog` reads `Building.buildStatus` (0xbaed9). `PKUtils.intervalToString:` (0x1e545) switches to days, hours and minutes at 86,400 seconds. | Map markers, speed-up dialogs, active workshop and research cards, and selected-object status use the same day threshold. Recipe duration labels keep their original, separate formats. |
| Sniper deployment card | `CHUDBattle.updateSoldiersList:` (0x123de1) enumerates a dictionary of type IDs. The binary specifies no fixed position relative to vehicles. | The sniper (2017) follows scouts (2005) and precedes vehicles. |
| Decoration durability and movement | In `data/configs/decor.xml`, wire (3001/3010) has 20 HP and the fence (3002) has 25 HP. All three have `canPass=0`. Barrels (3005), ammunition (3006) and the portable toilet (3009) have `canPass=1` and no configured HP. | In battle, units can also cross and stop on medicine crates (3004). Barricades still block movement. |
| Rare battle drops | The 3% and 4% destruction entries for Iridium (4807) and Enemy Technology (4808) use integer percentages. | These entries use 4.5% and 6%. Saved campaign receipts retain the probability used for their roll. |
| Battle result portraits | `BattleEndDialog.addItems:inList:isEnemy:` selects separate icons for tiers of tanks and artillery and for some infantry types. The dialog has no dedicated Sergeant Skalov icon. | Result portraits follow the model used in combat. Where the result dialog lacks a tier icon, the client uses the matching unit portrait. Sergeant Skalov uses his idle sprite. |
| Harvester construction | `Building.updateStatus` displays frames 1 and 2 over the two halves of construction and frame 3 once the timer ends. Frame 0 depicts the ruin. | Construction uses those frames and the original Harvester artwork. |
| Health bars | The battle HUD displays health on selection and during a hit. | The map settings toolbar can keep a compact bar visible above wounded units and buildings on both sides. The setting is off by default. |
| Surrender | The white flag confirmation returns directly to base. | Surrender opens the defeat screen. Closing the screen returns the player to base. |

The server alternates the Fast Zombie and Skalov gold top-50 bonuses at weekly rollover. Gold starts at 10,000 points. Raid glory uses the actual defending squads in the saved opponent snapshot, including their combat upgrades. Offline-generated bases have varied clearance on owned plots. Rare guest squads are limited to one per base.

In the IPA-only build, tapping a wounded squad’s timer consumes one finished training order of the same type, restores the selected squad and frees its camp or factory. Without a ready order, the tap opens the normal recovery flow. Unit markers have their own visibility setting and take precedence over a land purchase beneath them. Flash oil barrels rotate through four directions and retain the mobile shop icon. After placing a mercenary, fuel barrel (3005), ammunition (3006) or portable toilet (3009), the placement tool stays open. Each confirmed placement is a separate purchase. Spending banknotes on energy during a battle requires confirming the price.

The client widens the iron field and its backing plate in training windows. Larger desktop windows scale above the 1080p reference size. Opening a base on a touch phone caps the starting zoom at 0.52 and preserves a farther saved view.

## Balance

| Rule | Original iOS build | Current version |
| --- | --- | --- |
| Harvester yield at 8 min / 30 min / 2 h / 8 h | 125 / 400 / 1,500 / 4,000 coins | 150 / 480 / 1,800 / 4,800 coins |
| Mine yield at 20 min / 1 h / 3 h / 8 h | 10 / 20 / 40 / 80 metal | 10 / 25 / 60 / 140 metal |
| Capacity per warehouse of types 1016 and 1035 | 750 oil, 75 metal | 1,300 oil, 90 metal |
| Capacity per standard tent | 12 | 15 |
| Time to regenerate 1 energy | 60 seconds | 30 seconds |
| Assault Infantry training cost | 150 coins | 175 coins, or 140 after the 20% discount upgrade |
| Mercenary Assault Infantry / Mercenary Scouts | Original prices and stats | 200 / 300 banknotes, zero population, and combat upgrades inherited from the equivalent squads starting at tier 2 |
| Hyena IFV | Original health and speed, 3 tiles of range | +1 health, +1 speed, and 4 tiles of base range for both Hyena variants in new battles. This covers PvP attackers and defenders and scripted reinforcements on both sides of the campaign. The standard Hyena reaches 5 tiles with its Academy range upgrade. Open battles retain their saved balance. |
| Sergeant Skalov, Zombie, and Fast Zombie | Original availability | Available in the single-player troop shop for 250, 100, and 200 banknotes, respectively. The player selects the placement cell and facing before confirming the purchase. |
| Move-and-attack ability | 2 energy when movement is required | 1 energy for the combined action, including the Hammer, Commandos, applicable mercenaries, and the Scout Zombie |
| Land purchase | Original prices | Half the original price in coins or banknotes |
| Harvesters | One | Up to three as crystal fields become available |
| Research Center | One | A second becomes available at level 10 for 1,000 coins and takes 10 minutes to build |
| Military ranks by lifetime Glory Points | 95 steps, up to 118,675 for General of the Army, 5th Class | Original titles, classes, and insignia with thresholds multiplied by ten. The highest rank requires 1,186,750 points |

Unit population has a minimum of zero, including mercenaries and Sergeant Skalov. Players received a one-time payment of 10,000 coins for each previously purchased plot. The plot earned through a quest was excluded.

Mine and Harvester contracts already underway retain their original payouts. Cancelling unfinished work refunds 50% of the resources and materials actually paid, rounded down. Free banknote offers for testing are available in the native game. PvP quests count the resources actually gained. Production collection and PvP loot respect available oil and metal storage.

## Campaign and PvP

- The server can assign Mini Siege to a share of bot raids or give rules, Mini Siege and a third defender (G2 or Mix v4) equal chances on bot and player bases. The assignment stays with the raid. Private replays record the actual defender on each turn.
- The native client runs the campaign, base, save, and original PvP tutorial locally. Completed missions can be replayed. Triggers evaluate the full movement path, including zones a squad crosses without stopping. Friendly campaign reinforcements use the player's unit tier, artwork, and combat upgrades as of mission launch.
- Asynchronous PvP uses server-owned profiles and Telegram sign-in. The Telegram Mini App signs in automatically. Players can visit bases, view defence reports, take revenge and compete for weekly league prizes. The bot's Friends menu supports invitations and removals, and accepted friends appear in the in-game list.
- The PvP action API exposes server timings for raid turn preparation, command execution and profile validation in the HTTP response.
- Weekly league rules are pinned when the season opens. Versions 4 and 5 require 2,000 seasonal Glory Points for Bronze, 6,000 for Silver and 10,000 for Gold. Gold ranks 1–50 earn 100 banknotes and a Zombie, plus Sergeant Skalov (v4) or a Fast Zombie (v5) on alternating weeks. A player who already owns Skalov receives Mercenary Troopers and 25 extra banknotes in his place. Gold ranks 51 and below earn 50 banknotes and a Zombie. Weekly points reset after payout, while lifetime Glory Points count toward the military rank. The profile shows the season countdown.
- The additional map settings can clear unit selection after a successful PvP move or attack. This is off by default.
- Battle results use original enemy artwork for destroyed troops and buildings, and display friendly artwork in grayscale for lost troops.
- New PvP battles use the full base map. Troops can be deployed by clicking a tile or dragging a squad onto it. Defenders use the base owner's upgrades and troop artwork.
- Finding a new opponent costs 10 coins per three full player levels. The server raid pool is 10% of the defender’s balances. Destroying the headquarters awards up to one-third of that pool for each resource. Building hits and available storage affect the final payout.
- The optional Evo18-P3-V9 attacker deploys a bot’s own army, uses 32 search simulations per combat decision, skips protected bases, waits 16 hours after human attacks and 24 hours after bot attacks, and skips players inactive for a week.
- Connected players can be attacked. A lost defence grants eight hours of protection even without a Ministry. A longer active truce keeps its deadline. The Ministry and hospital open on the first tap while their timers run. Selecting either keeps its timer in place and shows the HP bar only once idle. Starting a normal attack ends a truce.
- Defenders can inspect units and buildings in recorded battles at 1×, 2× or 4× speed, pause, step forward or backward and exit to the last 50 defence reports. The history and replay controls share the original PvP button frames. Playback buttons use the regular click sound. Unavailable revenge buttons stay visible and disabled. The viewer replays archived positions and events without running the current AI.
- A defender who lost resources has 16 hours to start one free counterattack against the invader’s pre-attack base. Victory refunds the actual losses. The invader keeps the loot. Counterattacks preserve protection, award no Glory Points and cannot start another counterattack. Older reports without a base snapshot cannot offer this option.
- Garrison units use their upgraded stats, terrain, supporting fire and return fire to choose positions and exchanges. Durable squads cover building approaches and screen ranged units. Retreats account for the value of the threatened unit and charge paths that would open behind it. A defender can take a survivable multi-turn route out of unanswered fire. Short-range chargers can guard allied ranged squads and use favourable countercharges.
- After a concentrated landing, outnumbered defenders can fire a lethal opening volley when withdrawing one squad would leave the others exposed. Hyena IFVs and ST-105 tanks can also operate independently against snipers, enemy armour and chargers. Their decisions account for current health, attack range, damage and the ST-105's infantry resistance.
- Each of levels 5–40 has eight active bots, two in each difficulty tier, with validated layouts and upgrades. Their HQ footprints are at least 11 tiles from dry deployment cells. From level 14, they own the dry approach plots around their main Harvester and post defenders nearby.
- New PvP raids show buildings ruined by earlier raids at full health. The owner's base keeps its damage and repair state.
- The base reward accounts for buildings, ready troops and their upgrades. Winning Glory Points drop to 65%, 40%, 25%, or 10% of the level-adjusted reward for attackers who are 5–9, 10–14, 15–19, or at least 20 levels above their opponent. Each win still awards at least one point.
- Buildings under construction use their construction-stage artwork, have standard building health, and block movement in PvP. Unfinished turrets cannot fire, and repairing a destroyed construction site restores its original construction timer. Damaged buildings can be repaired by clicking the ruins or the wrench marker. Visiting another base shows buildings at work and troops assigned to a mission or PvP match.

## Unit recovery

- Campaign losses and losses while attacking in PvP are recorded when they occur and appear as casualties on the owner's base, including when returning from an unfinished battle. Defending losses apply inside the raid. Wounded squads disappear after 24 hours unless recovery begins. Wounded and recovering squads count toward the population limit and are unavailable for deployment or PvP defence.
- Once placed, the Flash hospital cannot be cancelled or sold, even as a ruin. Treatment requires a completed hospital and never consumes a finished training order. A completed hospital accepts one infantry treatment per operational training ground and one vehicle repair per operational factory. Production can run at the same time. Damage or demolition reduces capacity for new orders. Paid treatments keep running, including jobs started before the upgrade. Select a casualty to begin treatment and tap the price below the patient's countdown to speed it up.
- Without the Flash pack, recovery takes a free, completed camp for infantry or factory for vehicles. The assigned building plays its training animation and sound. Click the recovering squad or its timer to open that building's training and banknote speed-up controls.
- Ordinary recovery takes the training time and charges 70% of the current training cost after Academy discounts, rounded up per resource. Existing recovery orders keep their original price and duration. The confirmation shows the cost and time, and resource shortages use the usual purchase prompt.
- Unique recovery costs `(ceil(level / 10) + 2) × coefficient` coins. Sergeant Skalov uses 1,500 coins and four hours. Fast Zombies and Mercenary Commandos use 1,000 coins and two hours. Zombies and Mercenary Troopers use 500 coins and one hour.
- Recovery restores the same troop with its current Academy upgrades. Owners can select, move, rotate or discard casualties. Discarding requires confirmation, frees the treatment slot and forfeits recovery costs already paid. Base visits show selectable casualties with smooth, looping death animations and the active recovery buildings at work. PvP attack maps include only available troops.

## Interface, artwork, and audio

- Sniper and Commando training completion markers use their separate icons from the IPA. The Hyena, SA-1000, and ST-105 markers are generated from their corresponding source icons during asset preparation. Active training and unit research windows show the unit's current tier portrait.
- A completed Laboratory order shows the crafted material's icon in its collection marker.
- Enemy vehicles use their restored colours, directions, action animations, and destruction animations. Skalov's deployment thumbnail uses his own model.
- The optional local palette pack gives allied zombies sand-coloured uniforms and enemy Skalov a dark uniform. The build takes animation metadata from the IPA for idle, movement, attack and death in eight directions. A build with the IPA alone uses the original sprites. Deployment, league prizes, season rewards and allied battle losses use full-body zombie squad portraits composed at build time.
- Single-player shop cards show zombie squad portraits and a larger, left-facing sprite of Skalov. The same Skalov sprite appears in his active training window.
- The HUD shows army population and both collected and available PvP loot. Web map controls can hide active building timers while keeping collection markers visible. The profile stores that preference. The browser stores an icon size setting that scales timers and collection markers together. The army counter has room for three digits on both sides of the slash at the standard HUD font size. Wounded and recovering squads use compact dark panels with red bandage and green medical-kit countdowns. Their default size is 75%. Timer text updates independently of map artwork.
- The Academy opens with its first card fully in view. Fully upgraded units have an “Upgrade tree” button. Banknote purchases for Academy and Research Center components require confirmation, as do speed-ups and cancellations. Buildings and crystal fields can be selected on the map.
- The Harvester uses the IPA's solo miner animation for the first contract, including its current balance recipe ID. Longer contracts use the vehicle animation.
- The in-game support button opens the community's Telegram group. The **Играть** button on the web welcome screen opens Telegram sign-in. In a regular browser, the code form opens as Telegram launches in another tab. The authenticated game opens immediately, and in-game Settings shows the multiplayer base code as the player ID. Friends lets players edit their nickname in place. Settings offers game-file downloads and PWA installation. The movable web map panel includes zoom, fullscreen, and a master volume control saved in the browser.
- The friends dialog shows the player's nickname, a Telegram bot shortcut, and cards with lifetime Glory Points and military insignia. In the bot, open your own card or another player's card to copy their base code. The friend list uses consistent rendering during taps and scrolling. League reward screens use a fixed center for the rotating light and show the Fast Zombie under that name.
- The web client supports mouse, keyboard, touch, and different screen sizes. The browser can reuse downloaded assets. The game requires a connection and stores progress on the server.

## Native training puzzles

The desktop AI lab offers three difficulty levels in a disposable profile. Players can control either army and ask the checkpoint to play one turn. Automatic opening moves play on screen before the first manual reply. Short exercises can play a verified first move that achieves the stated goal against every legal reply within the turn limit. The client ends each graded exercise on its stated condition or deadline. The exam reports optimal opening choices and completed model lines by category. The isometric position editor saves local formations for play or a headless exam. Crossfire exercises support a prescribed approach before the player responds, and opposition drills protect an actual headquarters or a chosen building. The editor can place and designate the target structure. The attacking opposition exercises begin on the visitor’s turn and grade the approach and target choice against the actual guard reply. Full raids and elimination arenas are available for playtesting. [Puzzle catalogue and controls](docs/ai-lab.md#tactical-puzzles)

Implementation references include the [balance rules](client/src/base/balance.rs), [unit recovery](client/src/base/unit_recovery.rs), [construction rules](client/src/base/construction/mod.rs), [PvP economy](client/src/online/pvp.rs), [bot generator](server/src/bots/generator.rs), and [asset preparation](tools/prepare.py).
