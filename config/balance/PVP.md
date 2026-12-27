# PvP continuity

An arena stores two content hashes in `rules`. The client and server compile the same tables. The save holds the original opponent, loot pool, entropy, stolen amounts and existing rule flags. It references the tables by hash so the replay and the AI can copy battle state cheaply.

## Changes supported during a raid

The loot archive covers allocation weights and bonuses, gold reserves, hit and headquarters payouts, the destruction threshold, tutorial rewards and the defender's truce. New battles use the current tariff. Existing ones use the archived tariff even after the player reconnects. Price and duration edits for buying or training a unit leave the combat hash unchanged.

After changing a tariff, generate the archive and commit its new file under `history/pvp/`. Published archives are immutable. Review the manifest and compare against the previous release before rollout.

```sh
python3 -B tools/balance/compile.py --archive-raid
python3 -B tools/balance/compile.py --check-release --diff "$PREVIOUS_BALANCE_DIR"
```

An arena without `rules` retains its original wire format. It resolves to the initial combat and loot hashes recorded in `tools/balance/raid_rules.py`. Older saves without a destruction threshold still use 30%.

Schema 2 includes `revenge_refund_percent` from [battle.yml](shared/parameters/battle.yml). The four entries correspond to zero through three stars. Percentages must be nondecreasing from 0 to 100. Settlement multiplies each original loss by the earned percentage and rounds down separately. A loss returns nothing. Schema 1 arenas retain a full refund on any victory.

## Deployment boundary

The combat hash includes unit stats, academy effects, mercenary sources, destruction drops and the combat parameters in `raid_rules.COMBAT`. Review that list when adding a parameter. Increase the evaluator version in `combat_version` when changing incompatible simulation code. The hash does not cover AI binaries, assets or independent policies such as league, event or chest rewards. Review those separately.

Build both client and server. Stop writers and run the candidate server with `--preview-profile-migration` before switching builds. An unfinished raid with incompatible combat rules fails validation. Keep the previous build serving those raids until they finish, or implement an evaluator for that version. A missing tariff requires restoring its published file and rebuilding. Never overwrite an arena's hashes to bypass the check.

Completed recordings play the stored deployment, turn deltas and visual events. They do not execute current combat rules. New deployments include the arena hashes alongside the recording's existing build metadata.
