# PvP raid history

Access the private archive through PostgreSQL. `raid_replays` stores the mission snapshot, deployment, and rules version at the start. `raid_replay_steps` stores each command, its events, and the state delta in the same transaction as the profile. `rules_version` contains the server binary's SHA-256. The `raid_battle_history` and `raid_battle_ai_history` views expose stars and actual honor changes.

| Status | Stored data |
| --- | --- |
| `in_progress` | Deployment and committed steps. |
| `complete` | Full replay and linked result. |
| `result_only` | Result only. The view uses the negative of `raid_results.id` as the battle ID. |
| `interrupted` | Deployment and steps committed before an API rollback. |

## Viewing raid history

From the project root, substitute your server address and run the query.

```bash
ssh -F ~/.ssh/config USER@HOST "sudo -n docker exec -i -e PGOPTIONS='-c default_transaction_read_only=on' warzone-postgres sh -c 'exec psql -X -P pager=off -v ON_ERROR_STOP=1 -U \"\$POSTGRES_USER\" -d \"\$POSTGRES_DB\"'" < tools/pvp/pvp_history.sql
```

The query lists replay statuses and recent raids. `defence_ai` identifies the assigned AI, and `used_ai` lists the controllers that actually replied. To filter the output, pass `-v attacker='Nickname'` or `-v defence_ai=siege-mini-v2-puct24` to `psql`.

```sql
\set battle_id 123
SELECT * FROM raid_battle_ai_history WHERE battle_id = :'battle_id';
SELECT format_version, rules_version, scene_seed, mission, deployment
FROM raid_replays WHERE battle_id = :'battle_id';
SELECT revision, rules_version, defence_ai, command, events, battle_delta
FROM raid_replay_steps WHERE battle_id = :'battle_id' ORDER BY revision;
```

To reconstruct a format 1 position, start with `deployment` and apply each `battle_delta` in `revision` order using `online_delta::JsonDelta`. SQL `NULL` means the state stayed the same. A UID links each event to its unit on the map. For training on full raids, select `complete` replays and check that each step uses the starting rules version.

## Garrison AI

By default, `WARZONE_PVP_SIEGE_PERCENT` assigns Mini Siege to a percentage of new bot raids. The remaining raids use rules.

For an equal trial on both bot and player bases, set `WARZONE_PVP_DEFENCE_TRIAL=thirds-v3` and `WARZONE_PVP_SIEGE_PERCENT=0`. Each new battle independently draws `siege-g15-171226`, `siege-mini-v2-puct24` or `siege-g2-131226` at Start. Counts can differ. The previous `thirds-v2` trial uses `rule-based` in the first slot. The earlier `thirds-v1` trial uses `siege-mix-v4-131226` in the third slot. The assignment and base type stay in the private replay. Steps record the actual controller, including fallbacks, and decision time in microseconds.

Run [the trial report](../tools/pvp/pvp_defence_trial.sql) with psql. Compare wins and stars within each trial and base type. Check open raids, interruptions and fallback rates before interpreting the results.

To restore Mix for new starts, set the trial to `thirds-v1`. To stop enrollment, unset the trial variable and restore the previous percentage. Restart the API. Open battles keep their original controller. Keep a binary that supports all assigned models until those battles finish.

## Checks and rollback

Against a test API with a separate database, run `python3 -B tools/pvp/pvp_replay_smoke.py --origin http://127.0.0.1:8091 --db warzone_test`.

Check the database backup before upgrading from a version that predates the archive. The server applies `raid_replay.sql` at startup. When rolling back to a binary without archive support, stop the API and use the release rollback script to mark open replays as `interrupted`. Preserve committed steps and profiles. [PvP deployment guide](pvp.md)


The active combat state and receipts since the last profile checkpoint are stored in
`game_profiles.raid_progress`. Before rolling back to a binary that predates this
column, stop the API and run the current binary with `--checkpoint-raids` using
the service database configuration. It folds live combat into the regular saved
profile without changing its revision. Install the rollback binary after the
command succeeds.
