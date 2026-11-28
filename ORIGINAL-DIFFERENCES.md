# Differences from Warzone 1.11.2 for iOS

This document describes the rules and presentation in 0.3.0. See the [changelog](CHANGELOG.md) for release history.

## Balance

| Rule | Original iOS build | Current version |
| --- | --- | --- |
| Harvester yield at 8 min / 30 min / 2 h / 8 h | 125 / 400 / 1,500 / 4,000 coins | 150 / 480 / 1,800 / 4,800 coins |
| Mine yield at 20 min / 1 h / 3 h / 8 h | 10 / 20 / 40 / 80 metal | 10 / 25 / 60 / 140 metal |
| Capacity per warehouse of types 1016 and 1035 | 750 oil, 75 metal | 1,300 oil, 90 metal |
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

Mine and Harvester contracts already underway retain their original payouts. Cancelling unfinished work refunds 50% of the resources and materials actually paid, rounded down. Free banknote offers for testing are available in single-player. PvP quests count the resources actually gained. Production collection and PvP loot respect available oil and metal storage.

## Campaign and PvP

- The single-player campaign, base, save, and original PvP tutorial run locally. Completed missions can be replayed. Triggers evaluate the full movement path, including zones a squad crosses without stopping. Friendly campaign reinforcements use the player's unit tier, artwork, and combat upgrades as of mission launch.
- Asynchronous PvP uses server-owned profiles and Telegram sign-in. Players can visit bases, view defence reports, take revenge and compete for weekly league prizes. Friends are managed through the Telegram bot and appear in the in-game list. Pending invitations are available through `/requests` and can be accepted or declined from the list or notification.
- Weekly league rules are pinned when the season opens. Version 2 requires 1,000 seasonal Glory Points for Bronze, 3,000 for Silver and 6,000 for Gold. Gold ranks 1–10 earn 100 banknotes, a Zombie and Sergeant Skalov. Gold ranks 11 and below earn 50 banknotes and a Zombie. Weekly points reset after payout, while lifetime Glory Points count toward the military rank. The profile shows the season countdown.
- New PvP battles use the full base map. Troops can be deployed by clicking a tile or dragging a squad onto it. Defenders use the base owner's upgrades and troop artwork.
- Finding a new opponent costs 10 coins per three full player levels. Revenge from the defence log is free. The server raid pool is 10% of the defender’s balances. Destroying the headquarters awards up to one-third of that pool for each resource. Building hits and available storage affect the final payout.
- Garrison units use their upgraded stats, terrain, supporting fire and return fire to choose positions and exchanges. Durable squads cover building approaches and screen ranged units. Retreats account for the value of the threatened unit and charge paths that would open behind it. A defender can take a survivable multi-turn route out of unanswered fire. Short-range chargers can guard allied ranged squads and use favourable countercharges.
- After a concentrated landing, outnumbered defenders can fire a lethal opening volley when withdrawing one squad would leave the others exposed. Hyena IFVs and ST-105 tanks can also operate independently against snipers, enemy armour and chargers. Their decisions account for current health, attack range, damage and the ST-105's infantry resistance.
- Persistent bots for levels 5–40 use four difficulty tiers and validated layouts and upgrades. Their HQ footprints are at least 11 tiles from dry deployment cells. From level 14, they own the dry approach plots around their main Harvester and post defenders nearby.
- New PvP raids show buildings ruined by earlier raids at full health. The owner's base keeps its damage and repair state.
- Winning Glory Points are reduced to 65%, 40%, 25%, or 10% of the level-adjusted reward for attackers who are 5–9, 10–14, 15–19, or at least 20 levels above their opponent. Each win still awards at least one point.
- Buildings under construction use their construction-stage artwork, have standard building health, and block movement in PvP. Unfinished turrets cannot fire, and repairing a destroyed construction site restores its original construction timer. Damaged buildings can be repaired by clicking the ruins or the wrench marker. Visiting another base shows buildings at work and troops assigned to a mission or PvP match.

## Unit recovery

- Campaign losses and losses while attacking in PvP are recorded when they occur and appear as casualties on the owner's base, including when returning from an unfinished battle. Defending losses apply inside the raid. Wounded squads disappear after 24 hours unless recovery begins. Wounded and recovering squads count toward the population limit and are unavailable for deployment or PvP defence.
- Recovery takes a free, completed camp for infantry or factory for vehicles. It uses the current training recipe, including Academy effects. Rare troops without a training recipe cost 10 banknotes. The confirmation shows the cost and time, and resource shortages use the usual purchase prompt. The assigned building plays its training animation and sound. Click the recovering squad or its timer to open that building's training and banknote speed-up controls.
- Recovery restores the same troop with its current Academy upgrades. Owners can select, move, rotate or discard casualties. Discarding requires confirmation, releases the building and forfeits recovery costs already paid. Base visits show selectable casualties with smooth, looping death animations and the active recovery buildings at work. PvP attack maps include only available troops.

## Interface, artwork, and audio

- Sniper and Commando training completion markers use their separate icons from the IPA. The Hyena, SA-1000, and ST-105 markers are generated from their corresponding source icons during asset preparation. Active training and unit research windows show the unit's current tier portrait.
- A completed Laboratory order shows the crafted material's icon in its collection marker.
- Enemy vehicles use their restored colours, directions, action animations, and destruction animations. Skalov's deployment thumbnail uses his own model.
- The optional local palette pack gives allied zombies sand-coloured uniforms and enemy Skalov a dark uniform. The build takes animation metadata from the IPA for idle, movement, attack and death in eight directions. A build with the IPA alone uses the original sprites. Deployment, league prizes, season rewards and allied battle losses use full-body zombie squad portraits composed at build time.
- Single-player shop cards show zombie squad portraits and a larger, left-facing sprite of Skalov. The same Skalov sprite appears in his active training window.
- The HUD shows army population and both collected and available PvP loot. Web map controls can hide active building timers while keeping collection markers visible. The profile stores that preference, and the browser stores the shared timer-size setting. Wounded and recovering squads use compact dark panels with red bandage and green medical-kit countdowns. Their default size is 75%. Timer text updates independently of map artwork.
- The Academy opens with its first card fully in view. Fully upgraded units have an “Upgrade tree” button. Banknote purchases for Academy and Research Center components require confirmation, as do speed-ups and cancellations. Buildings and crystal fields can be selected on the map.
- The Harvester uses the IPA's solo miner animation for the first contract, including its current balance recipe ID. Longer contracts use the vehicle animation.
- The in-game support button opens the community's Telegram group. The welcome screen provides single-player, multiplayer sign-in, PWA installation, and save import. The movable web map panel includes zoom, fullscreen, and a master volume control saved in the browser.
- The friends dialog includes a base code, a Telegram bot shortcut, and cards with lifetime Glory Points and military insignia. The friend list uses consistent rendering during taps and scrolling. League reward screens use a fixed center for the rotating light and show the Fast Zombie under that name.
- The web client supports mouse, keyboard, touch, and different screen sizes. Completed asset downloads can be reused, and single-player saves live in IndexedDB with export and backup recovery.

Implementation references include the [balance rules](src/balance.rs), [unit recovery](src/unit_recovery.rs), [construction rules](src/construction.rs), [PvP economy](src/pvp.rs), [bot generator](server/src/bot_generator.rs), and [asset preparation](tools/prepare.py).
