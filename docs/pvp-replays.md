# PvP raid history

Access the private archive through PostgreSQL. `raid_replays` stores the mission snapshot, deployment, and rules version at the start. `raid_replay_steps` stores each command, its events, and the state delta in the same transaction as the profile. `rules_version` contains the server binary's SHA-256. The `raid_battle_history` and `raid_battle_ai_history` views expose stars and actual honor changes.

| Status | Stored data |
| --- | --- |
| `in_progress` | Deployment and committed steps. |
| `complete` | Full replay and linked result. |
| `result_only` | Result only. The view uses the negative of `raid_results.id` as the battle ID. |
| `interrupted` | Deployment and steps committed before an API rollback. |

## Storage and compatibility

Use `raid_replay_all_steps` for historical reads, training exports and reports. Filter on `battle_id` before expanding a replay. Only the defender may open a normal recording. For a revenge recording, either participant may watch. The API removes private inventory identifiers and clears the recovery amounts before playback. The client fetches the visual steps once and seeks locally. Keep access to the SQL view restricted to trusted operators.

On startup the API adds nullable `raid_replays.packed_steps` and `raid_replays.pack_after_ms` columns, a partial index and the read view. Each API process waits a minute, then tries to pack one completed format 1 battle per ten seconds using an idle connection. With no work or no available connection it waits another minute. It skips locked rows, active raids, unknown versions and results less than 24 hours old. Oversized histories (over 4,096 steps or 16 MiB of step JSON) stay in the original table. The worker schedules a new size check after seven days. It checks the step count before serializing rows. Investigate repeated errors for the same ID in the service logs.

The worker groups ordered steps in a JSONB array. PostgreSQL uses PGLZ for compressible TOAST values. Small values may stay inline. Each transaction reads the array back and compares every expanded row with the originals. A mismatch rolls back the move. Readers see a single consistent version in the view. Ordinary battle commands and settlement never wait for the worker to compress their own replay. Space in the step table becomes reusable after vacuum. Allow for both copies and WAL during catch-up.

Back up the full database before rollout. Set `WARZONE_REPLAY_PACKING=0` on all API processes and restart to pause compaction while preserving both read paths. Update older private queries against `raid_replay_steps` to use the view before enabling packing. Old binaries read only unpacked steps. Before starting such a binary, pause packing and run the [restore batch](../tools/pvp/replay_restore.sql) repeatedly with `psql -X -v ON_ERROR_STOP=1 -f tools/pvp/replay_restore.sql` until it reports zero. Allow disk space for expanded rows and indexes. Verify the count before switching versions.

```sql
SELECT count(*) FILTER (WHERE packed_steps IS NOT NULL) AS packed,
       count(*) FILTER (WHERE result_id IS NOT NULL AND packed_steps IS NULL
                        AND format_version = 1) AS unpacked_complete
FROM raid_replays;
```

## Verify a private offline copy

Use a private working directory and a read-only PostgreSQL connection. The [export](../tools/pvp/replay_export.sql) selects one finished format 1 battle with a matching result. It includes account IDs, internal command data and any legacy deployment model override needed to interpret the replay. Treat the files like database backups. Keep them out of the web root and source control.

Run from the repository root with the usual PostgreSQL connection variables. Replace 123 with a completed battle ID.

```bash
(
  set -eu
  umask 077
  work=$(mktemp -d)
  printf 'Private directory %s\n' "$work"
  psql -XqAt -v battle_id=123 -f tools/pvp/replay_export.sql > "$work/battle.json"
  test -s "$work/battle.json"
  python3 -B tools/pvp/replay_archive.py pack "$work/battle.json" "$work/battle.wzrp"
  python3 -B tools/pvp/replay_archive.py unpack "$work/battle.wzrp" "$work/check.json"
  cmp "$work/battle.json" "$work/check.json"
)
```

WZRP v1 wraps the original UTF-8 bytes in zlib with a length and SHA-256 checksum. The tool expects at least one ordered step and at most 16 MiB of JSON. It refuses to overwrite an existing file. Only unpack trusted copies. A successful comparison verifies the exported bytes. Behavioural replay tests still require the appropriate game build and assets.

The WZRP file is an independent offline copy. PostgreSQL remains the source of truth. No external storage is required.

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
FROM raid_replay_all_steps WHERE battle_id = :'battle_id' ORDER BY revision;
```

To reconstruct a format 1 position, start with `deployment` and apply each `battle_delta` in `revision` order using `online_delta::JsonDelta`. SQL `NULL` means the state stayed the same. A UID links each event to its unit on the map. For training on full raids, select `complete` replays and check that each step uses the starting rules version.

## Garrison AI

By default, `WARZONE_PVP_SIEGE_PERCENT` assigns Mini Siege to a percentage of new bot raids. The remaining raids use rules.

Set `WARZONE_PVP_DEFENCE_TRIAL=spatial-v1` and `WARZONE_PVP_SIEGE_PERCENT=0` for the 0.7.6 split. At Start, player and bot bases each have a 50% chance of receiving `siege-g15-171226` and a 50% chance of receiving `siege-spatial-g15-v1`. The latter combines spatial policy priors and G15 priors for the first four paid replies and uses G15 search throughout. Resuming a raid restores the recorded defender and its memory even if enrollment has changed. Counts can vary. The independent [automated attack trial](pvp.md) records the actual attacker revision in `attacker_ai`. The report separates human commands and bot revisions in `by_attacker`.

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
