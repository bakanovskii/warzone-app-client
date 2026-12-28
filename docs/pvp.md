# PvP development and deployment

## Local testing

Open `/?gift=newyear2027` on the game origin to test the [seasonal gift](../config/events/README.md). Sign in if needed. The browser submits the claim for the current session. A signed Telegram launch and the web link share the same reservation. During a battle, check the wallet after returning home.

The API links the [shared game library](../shared/Cargo.toml) with its default features. The [desktop and browser client](../client/Cargo.toml) enables `ui`. The API has a separate lockfile, so check both builds after editing game rules or profile formats. With a prepared pack, `python3 -B tools/check.py --prepared --postgres` runs both sets of checks and the optimized PostgreSQL suite.

Build the web client first. Create a separate PostgreSQL database called `warzone_test`, owned by your local database role.

```bash
CARGO_TARGET_DIR=target/server cargo build --manifest-path server/Cargo.toml --locked
export WARZONE_DATABASE_URL="host=/var/run/postgresql dbname=warzone_test user=$(id -un)"
WARZONE_TEST=1 WARZONE_TEST_RAIDS=1 target/server/debug/warzone-pvp
```

The local web proxy gives each listening port its own session cookie. The Telegram challenge expires after five minutes. A verified game session lasts 30 days. To keep sessions across API restarts, set a persistent private `WARZONE_AUTH_KEY` (at least 32 bytes) in each test API’s environment. Without that setting, a test API generates a new key on startup.

In a second terminal, run `python3 -B tools/web/serve.py --port 8083 --pvp-port 8091` and open <http://127.0.0.1:8083/>. To test signup, use a private browser window, select **Играть** and **Открыть Telegram**, and copy the `t.me` link from the tab that opens. Use that link to generate a code and enter it in the game tab. The game opens directly. To rename your base, tap the nickname in the home HUD.

```bash
python3 -B tools/pvp/pvp_smoke.py --origin http://127.0.0.1:8083 --telegram-code new --link 'PASTE_LINK'
```

`new` creates a fresh test identity for each login. Use `echo` or another named fixture to return to the same test base. The code generator uses the test API’s simulated Telegram webhook and works without a bot token.

For a read-only check, run `python3 -B tools/web/check_stand.py --port 8083 --web web/dist` from the matching revision. Supply the actual candidate directory if it is staged elsewhere. The check compares the served page, worker, versioned resources and offline bundle to that directory. It fetches large files in two ranges and verifies the API build and upgrade responses without a session cookie. It uses only loopback HTTP and requires a test API.

Run the full PvP smoke tests with a fresh test database. Accounts are `alpha`, `bravo`, `charlie`, `delta`, `echo`, `foxtrot` and `golf`.

```bash
python3 -B tools/pvp/pvp_smoke.py --origin http://127.0.0.1:8083 --db warzone_test
python3 -B tools/pvp/pvp_delta_smoke.py --origin http://127.0.0.1:8083 --db warzone_test --draft
```

With this disposable test server running, run `WARZONE_WEB_URL=http://127.0.0.1:8083/ node web/tests/browser_smoke.mjs` to check Telegram sign-in, online game startup and relaunch with cached assets. The script uses the `echo` Telegram fixture by default and requires Node 22+ and Chromium.

Run `python3 -B tools/pvp/check_postgres.py` to check the database-backed Rust tests on Linux. Install the PostgreSQL server tools and put the matching `pg_config` on your path. The runner builds the optimized tests with one Cargo job, ignores inherited database and game settings, starts PostgreSQL on a private Unix socket, runs the database cases serially and removes the temporary cluster on shutdown. For faster iteration on database logic, use `python3 -B tools/pvp/check_postgres.py --debug`. Both profiles exercise manual raid settlement, truce handling and replay records with a scripted attacker. The default optimized suite also runs the pinned and spatial attack models end to end under the game's 30-second limit. Reserve CPU capacity for those two searches. Run ordinary server tests separately with `CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml`.

Set `WARZONE_TEST_BANKNOTES_FLOOR` on a test server to top up a wallet when its profile opens at base. Balances above the floor stay as they are. Credits are saved through the normal resource receipt.

### Test units and league rewards

Use the PostgreSQL connection settings of the local test API. Set `PGHOST` and `PGPORT` if it uses a custom socket or port. Set `ACCOUNT` to an existing base code, nickname or fixture name. Each command queues a separate grant. Finish any battle and reload the profile at the base with enough free space for the units.

```bash
export PGDATABASE=warzone_test
ACCOUNT=echo
python3 -B tools/pvp/pvp_smoke.py --grant-skalov "$ACCOUNT"
python3 -B tools/pvp/pvp_smoke.py --grant-zombies "$ACCOUNT"
python3 -B tools/pvp/pvp_smoke.py --grant-awards "$ACCOUNT" --league silver --rank 1
python3 -B tools/pvp/pvp_smoke.py --grant-awards "$ACCOUNT" --league gold --rank 1
```

The direct Skalov grant works once per profile. Silver top 50 gives a Zombie and 50 banknotes. Gold top 50 gives a Zombie, the rotating bonus unit and 100 banknotes. Seasonal units and energy cans go into the inventory. Only a confirmed placement consumes a unit. Owners of Skalov, including players who still have him in the inventory, receive Mercenary Troopers and 25 extra banknotes in his place. Test awards use the open week’s reward schedule and leave league standings unchanged.

Each `--grant-zombies` request adds one Zombie and one Fast Zombie together. The pair stays in the queue until both units fit on the base. This grant leaves banknotes and league rewards unchanged. With `WARZONE_TEST_RAIDS=1`, the `alpha` fixture also receives a starting pair once per profile.

### Trigger a single test defence

Set `PGHOST` to the local test PostgreSQL socket directory and `PGPORT` to its port. Use the same server binary and pack as the test API. The defaults are `target/server/debug/warzone-pvp` and `assets/pack`. Override them with `WARZONE_PVP_BINARY` and `WARZONE_PACK` when needed.

```bash
python3 -B tools/pvp/pvp_smoke.py --db warzone_test --bot-attack "$ACCOUNT"
```

This runs one test battle immediately with a randomly selected bot using the configured attacker or trial. The default is Evo18-P3-V9. It bypasses the truce and matchmaking cooldown for this request. It can change the test profile’s resources, protection and league score. Finish active raids first. Reload the base and open Defences to watch the replay. A loss with loot offers revenge. The command does not change the running server's schedule.

### Compare garrison AI locally

Set `WARZONE_TEST_PVP_POLICY` and `WARZONE_TEST_PVP_VALUE` to the two checkpoints when starting a server with `WARZONE_TEST=1`. The server uses PUCT96 for the garrison in ordinary PvP raids. Use the same build with both variables unset for the rules-based control. Give the instances separate test databases, API ports and browser hostnames so their saves and login cookies stay independent.

Seed both test databases with the same fixtures using `python3 -B tools/pvp/pvp_smoke.py --ai-bases --db warzone_test`. Log in to each browser instance as `ai-tester` using the test Telegram code command above, then find an opponent. Compare raids against the same base with the same deployment. Set `WARZONE_AI_TRACE=1` to log decisions and point `WARZONE_AI_RECORD` to an existing JSONL file to save the model's positions for analysis.

## Player identities

The website signs in through the Telegram bot. A Telegram Mini App launch uses the signed Telegram session. Existing visitors can still link Telegram to their legacy base. Include `external_identities` in backups to preserve provider bindings. Keep the same account ID when adding a provider and refuse any attempt to merge bases. A player with only a retired sign-in method cannot log in until a supported identity is linked.

## Releases

The local helpers live in the ignored `.local/deploy/` directory. On the configured deployment machine, run `bash .local/deploy/deploy_game.sh` for a combined web and API release that preserves the existing opponent pool. The `--maintenance` mode stages both builds before stopping the service and is available for releases that require a migration window. The API and web helpers publish their respective components separately. The PvP helper also imports the reviewed opponent pool.

Publish the full `web/dist/` output, including the service worker. Publish `version.json` last via an atomic rename. The API reads this file on each profile, action, presence and nickname request. Set `WARZONE_WEB_VERSION` to the live manifest path when the web root and API working directory differ. The default is `web/dist/version.json`. In production, the fallback is `version.json` next to the executable. The deployment helpers install this copy at `/srv/warzone/version.json`. Keep both copies identical on rollback. A missing or invalid production manifest blocks gameplay with HTTP 503. A test API started before the first local web build can run without the default file until it first appears.

The API checks the [shared gameplay fingerprints](../config/README.md#shared-release-compatibility) on requests. A missing or mismatched balance, contract or scene blocks play with HTTP 503. A matching release with a stale client identifier returns HTTP 426. A shell-only build reads all three values from the actual WASM. The first release from a manifest without all three fields requires a full web build and a matching API. A soft update with missing or changed fields fails before publication.

Builds require an update by default. For compatible web changes only, use `python3 -B tools/build/build.py --web --soft-update` (or `--web-shell-only --soft-update` for the shell). Start with the previous published `web/dist/version.json`. The build retains the previous ID and compatible IDs until the next mandatory release. The local `deploy_web.sh --soft-update` helper checks that the previous manifest matches the live release. Use a mandatory combined release for gameplay or API changes.

Forward `X-Warzone-Build` in both directions, including on 204 and 426 responses. Clients send the ID embedded in the loaded page. An unknown or missing ID gets HTTP 426 before profile changes. An accepted older ID gets the current version in the response header. The 25-second presence check also runs on visibility and connection recovery. Older clients without the update handler need one manual reload.

On localhost, open `/?update=required`, `/?update=soft` or `/?update=retry` to preview a dialog. The settings menu also offers previews on loopback or after a test API response with `X-Warzone-Test: 1`. Previews do not trigger navigation or exempt the client from real version checks.

Reverse-proxy `/api/pvp/*` over HTTPS to the API listener, including `/api/pvp/telegram/webhook`. Configure the service account with `WARZONE_DATABASE_URL`, preserve the existing `WARZONE_AUTH_KEY` on upgrades and leave test mode disabled. Keep the Telegram token and webhook secret in a private file with mode `0600`. Generate the webhook secret with `openssl rand -hex 32`.

The bot's Play button opens its `warzone` direct-link Mini App. Point this App at the same HTTPS origin as the browser client and PvP API. Mini App login verifies the launch data with `WARZONE_TELEGRAM_BOT_TOKEN` locally and uses the existing Telegram account. Set `WARZONE_TELEGRAM_CHAT_URL` to override the community link on the bot's welcome photo.

To register the webhook, load the private environment file and run `python3 -B tools/pvp/telegram_webhook.py https://<public-origin>`. The script verifies the bot before updating its webhook and command hints.

If the production host cannot connect to `api.telegram.org:443`, forward a loopback port through a host that can reach it. Run `ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:18443:api.telegram.org:443 USER@RELAY` as a service on production. Restrict the relay key to the production IP and that one destination. Use the existing SSH server on the relay.

From production, check the tunnel with `curl --connect-to api.telegram.org:443:127.0.0.1:18443 --max-time 10 -sS -o /dev/null -w '%{http_code}\n' https://api.telegram.org/`. Set `WARZONE_TELEGRAM_TUNNEL_PORT=18443` in the private PvP service environment and restart the API. Notification delivery and callback acknowledgements use this socket and still verify Telegram's TLS certificate. Incoming webhooks keep their HTTPS route. Remove the variable and restart the API to use the direct connection again.

If Telegram also times out connecting to the webhook, set `WARZONE_TELEGRAM_LONG_POLL=1` on a single API instance and restart it. Switch the bot to polling with `deleteWebhook` and `drop_pending_updates=false` so Telegram keeps outstanding updates. The API uses the same Bot API connection for `getUpdates` and replies. To switch back, remove the polling setting, restart the API and register the webhook again without discarding pending updates.

Long polling queues up to 32 replies in memory. A failed delivery gets at most three attempts within the lifetime of the code, or 60 seconds for an ordinary reply. The worker respects Telegram's retry delay. A restart can lose pending replies. A missing login reply may require a new code. The webhook continues to return its reply directly.

See [private PvP replays, migration and rollback](pvp-replays.md) for the battle archive.

### Preflight and recovery

The [release verifier](../tools/build/release.py) works offline. Run it from the candidate checkout. Compare compiled inputs with the API executable, the actual WebAssembly, the packaged scene and the previously published balance catalog.

For web releases it recomputes the build ID from the resources in the service worker, checks the download manifest and reads the complete `warzone-cache.wzcache` bundle. Run it on the distribution before transferring files. A soft release must retain the compatible build list of the version actually in service. Rebuild from its manifest if another update intervened.

```sh
python3 -B tools/build/release.py --previous "$previous/config/balance" \
  --pack assets/pack --web web/dist --api target/server/release/warzone-pvp
```

`warzone-pvp --release-info` reads the selected pack and prints the three shared fingerprints plus the API-only rules and events. It opens no listener or database. Keep these diagnostics and the balance archives out of the web distribution. Use [the scene comparison](../config/maps/README.md) and a migration preview on a disposable snapshot before a pack change.

For recurring deployments use one private `--state` directory per environment in place of `--previous`. Pass `--published` with a copy of the pre-deployment web manifest. The verifier checks the recorded catalog against that manifest. A partial deployment must retain all shared fingerprints. A full migration from a legacy manifest lacking those fingerprints requires independent profile validation. An installation with current fingerprints and missing state must restore the matching previous snapshot first.

After a successful combined deployment, repeat the check with `--record`. The same applies to a verified API-only release using the pre-deployment manifest. A web-only update leaves the API catalog intact. The verifier keeps immutable snapshots and replaces `current.json` only after copying and checking the complete catalog. It does not publish artifacts. Back up this directory alongside the matching binaries, pack, web distribution and database. To recover a lost baseline, check out the **deployed revision**, verify both of its installed artifacts against it, then use `--state` and `--record` with that pair in an empty private directory. Never initialize recovery from unshipped changes.

The API advertises delta versions, command IDs and structured energy errors via `X-Warzone-Profile-Features`. A missing header or unsupported delta sends a single command and requests a snapshot response. When both sides support the selected delta and command IDs, the browser can resend the same bytes with the original ID after losing a response. An ambiguous unkeyed failure requires a profile refresh. HTTP 400 with `code: insufficient_energy` refreshes the profile without replaying the action. An untyped error or a localized message cannot trigger energy recovery. Publish changes to this contract as a mandatory update.

### Profile migration and raid journals

The API serves v2 profiles only. Use a mandatory browser update and switch the API and WebAssembly together. A server starting against a database with old profiles stops before serving players. The v1 reader remains available for offline conversion, native save import and recovery. No request rebuilds a profile from audit blocks.

The profile stores the current world, balances, timers, campaign wins, recovery timestamps and counters. Its indexed receipts cover object origins, open orders, unsettled missions, reward evidence and recent commands. The number of retained receipts depends on the base and open operations. It is not a fixed count. The profile revision in PostgreSQL identifies a committed save. The sequence inside the save identifies an individual event.

After 512 events beyond the previous durable boundary, the next eligible home transaction keeps 32 recent events and the evidence still needed by gameplay. It appends the new range to `profile_event_blocks` and commits the new state and command response together. Monitor this table separately from live profile sizes. Older blocks and pre-migration backups are independent of normal reads. PostgreSQL may store and compress large values out of line. Active raids keep their snapshots and progress until settlement.

The current client uses delta protocol 2. A change to the checkpoint facts sends a full snapshot. Other commands can use deltas, including verified removals by position and sequence. A stale revision must fetch the current profile before another command. The API never serves a cached command response from an earlier profile revision.

#### Updating an existing v2 deployment

Normal API requests and profile migrations use the gameplay subset of the scene. The loader keeps geometry, placement directions and the original scene digest, then discards presentation data. Bot generation and release inspection still load the complete pack and validate the artwork.

The API validates mandatory settings and checks the installed scene, balance and contract before changing player state. An empty store can receive its first installation record at startup. Existing profiles require a matching record, including after a restore. If it is absent or outdated, preview the new pack on an isolated restore first. Stop all writers and back up the live database before installation. Preserve the previous API and pack for rollback.

The first release after 0.7.3 needs a full pack and API deployment, including when the scene stays the same. Run `bash .local/deploy/release.sh --apply` on the deployment machine. With writers stopped, the installer points `WARZONE_PACK` at the staged pack and calls `warzone-pvp --install-pack OLD_PACK`. It checks compatibility, rejects mixed seeds and stops if the old land credit queue still contains unpaid grants. Resolve those on the previous release before retrying.

For [home terrain changes](../config/maps/README.md#versioned-home-upgrades), run `WARZONE_PACK="$next" warzone-pvp --preview-pack "$current"` on an isolated restore of the database with the candidate API. The preview takes the same exclusive locks and rolls back the transaction. Resolve every conflict and repeat the preview on a fresh restore. Stop writers and back up the database, release state and both artifacts before installation. Verify the installation count and retry the same command with `--install-pack` on the restore. A repeat must report zero updates. After an installation commits, restore the database and matching release together if rollback is needed.

Changing the combat evaluator version changes the shared release contract even when the map and prices stay fixed. Preview the installation in this case too. If an active raid still requires an earlier evaluator, let it finish on that release or provide a compatible migration before installing.

The installer checks human profiles for missed energy, XP and defence corrections and validates active raids in their saved language. A changed profile gets a new external revision and its previous reply expires. The installation receipt and changes commit together. Repeat the installation when the shared rules change even if the scene stays the same. The installer skips conversion only when the scene, balance and shared contract all match the receipt. An older receipt with just the scene is rechecked once. A retry still rejects mismatched profile seeds.

New content no longer triggers automatic hospital or land grants. Keep the 0.7.3 binary and the old backups through the rollback window.

#### Auditing retained events

Register each new profile event in `shared/src/base/production/events.rs` with its exact JSON label and retention policy. Writers use `EventKind`. Keep the label stable across releases because exported saves cover it in their checksum. Move a retired label to the historical section when its last writer goes away. The four one-time refund labels are historical adjustments. Reading or compacting them never pays the player again.

After publishing this version, run `bash .local/deploy/profile_events.sh` on the deployment machine. Use `--json` for the full inventory. The optional final argument is an internal account ID. To query a local copy, set the API database connection and run the binary directly.

```sh
warzone-pvp --profile-event-report
warzone-pvp --profile-event-report "$ACCOUNT_ID"
```

The read-only report combines the profile, split battle history and in-progress actions in one consistent snapshot. A full scan reads every current profile including bots, so run it off peak or against a restored copy. The report excludes the archive because a stored block can overlap evidence retained for gameplay. Each run measures the current inventory. Compare snapshots over time without adding their counts.

- `unknown_receipts` and `profiles_with_unknown` should normally be zero. Check `kinds` for the affected types, their profile counts and the largest count on one base. The scoped report also gives the first sequence per type.
- `retained_through_checkpoint` counts evidence whose sequence is at or below the last durable boundary. These receipts can still prove ownership, outstanding orders, wounds or rewards. A nonzero value is expected.
- `adjustment` identifies historical operator corrections. New unclassified types remain in the profile. A malformed receipt can still fail ordinary validation.
- The API emits `profile_unknown_event` after a successful player command or profile open that appended an unknown type. Logs omit account and payload data and sample up to 32 distinct labels per process. Inspect the report for imports, manual edits and other writers. The report groups unsafe and excess labels under `[other]`.

When an unfamiliar type appears, find its writer and readers before registering it. Keep the receipt until a test covers the relevant validation, two checkpoints and a cold reload. Never replay a payment or grant to repair the log.

#### One-time cutover from v1

1. Use the same game pack and database settings as the API. Confirm the schema is current. Rehearse on a restored copy and retain a tested full database backup, the previous executable, web files and pack. Budget disk space for the copied rows, new values, WAL and temporary growth.
2. Run the new binary with `--preview-profile-migration`. This checks a read-only snapshot, including bots, active raids and split saves. Compare profile counts with the database. A mismatched seed or invalid state must be investigated before proceeding.
3. Block ingress and stop every API instance, scheduled writer and bot import. Allow existing transactions to drain. Run `--migrate-profiles` once. The conversion locks the affected tables and runs in a single transaction. It saves the previous columns and last retry receipt, refreshes the lookup fields, advances the external revision and invalidates the old reply. The conversion does not execute game commands. On failure check the transaction outcome before deciding whether to retry.
4. While writers are stopped, run the preview again. Require zero conversions pending, matching totals and valid active raids. Publish the compatible API, pack and required web build before opening ingress. Keep a maintenance window short enough for any running battle timers. A maintenance pause does not freeze wall-clock deadlines.
5. Before any new writes, `--rollback-profile-migration` restores the saved rows and previous command replies. The tool checks the cohort, revisions and PostgreSQL tuple versions. If any row changed, stop and reconcile. Restoring an old dump after play resumed would lose progress. Keep the backup under the same access restrictions as the live database.

Only the 0.7.3 release helper supports the original deployment cutover flag. For historical v1 archives use its binary on an isolated copy. The current API checkpoints v2 automatically. `--checkpoint-raids` materializes split raid storage and cannot undo a profile migration.

### Compare multiplayer performance

Profile opens, presence updates and commands first try the account lock without waiting. Contention allows up to two seconds per lock, subject to the remaining portion of a shared 12-second window from handler entry and any stricter database setting. The window includes queue time and transaction retries. It limits account lock acquisition only. Other queries and simulation can still take longer. The server reports contended waits under `game_latency category=account_wait`.

HTTP 423 indicates the attempt could not acquire the account lock in time. The transaction rolls back without an automatic retry. If the browser already lost an earlier reply for the same command, it requests a snapshot to check the outcome. The earlier attempt may have committed. Maintenance and background jobs keep their own locking rules.

Production checks share a derived index over the profile's existing receipts. The start sequence distinguishes orders restarted in the same second. The server and client rebuild the index from the same data after a cold read. Appends within a block invalidate only the tail. The index is excluded from profile JSON, deltas and checksums. No database or save conversion is required. Keep the original receipts available during archive maintenance.

Record `Server-Timing` from `/api/pvp/profile/action` while exercising ordinary turns, the last turn, the initial search, and the next opponent. `outside_tx` is the combat snapshot and simulation stage. `X-Warzone-Defence-Projection` distinguishes a cached opponent layout from a cold load. `X-Warzone-Preview` identifies an already prepared response for that attacker. Evaluate the search paths separately.

On the write path, `daily_finish` measures Combat Mission settlement, `award_delivery` covers the final reward check and any resulting validation, and `archive` includes the checkpoint decision. These stages are included in `finalize`. Do not add them to the total a second time.

For profile opens, compare `profile` (preparation), `profile_decode` (JSON decoding within preparation) and `response_json` (encoding the snapshot). For actions, `profile_decode` is part of `raid_load` during speculative raid simulation or `load` during a locked read. A cache hit skips decoding. These nested timings overlap. Measure transfer time at the proxy or browser separately.

Successful requests that take at least 250 ms inside the profile or action handler emit `slow_game_request` with a category and timings. These samples exclude fast requests, so use the full request population for percentiles. For example, inspect the last 15 minutes with `journalctl -u warzone-pvp --since "15 minutes ago" -g slow_game_request`.

The API also logs `game_latency` per active category about once a minute. It counts completed profile and action handlers after request extraction, including worker queueing and retries. Errors are counted separately. Successful durations have a sum and maximum in microseconds and ten non-cumulative buckets with inclusive upper bounds of 10, 25, 50, 100, 250, 500, 1000, 2500 and 5000 ms, followed by overflow. Sum corresponding bucket counts across windows before estimating percentile bounds. Daily reads and claims use `daily_read` and `daily_claim`.

`game_stage` groups completed operations by category and stage for the same reporting interval. It omits skipped or zero-duration stages. The p50, p95 and p99 fields are upper bounds from the latency buckets, capped by the observed maximum rounded up to milliseconds. Compare the sample count alongside each value. The `pool_wait` latency category measures connection acquisition through the service pool, including failed attempts in its error count. Nested stages overlap.

Each `game_memory` line reports process RSS, peak RSS since startup and available host memory in KiB where procfs provides them. Cache entries and serialized bytes are current eviction charges. They exclude decoded overhead and outstanding references. Hits and misses count successful journal loads since the previous report, including stale entries as misses. These logs omit player identifiers.

Compare `game_latency category=presence` counts per visible player-minute at similar activity levels. Each acknowledged command that advances the profile resets the next 25-second polling deadline relative to dispatch. Idle clients keep polling. Returning to a visible tab or reconnecting triggers an immediate check.

`game_defence` counts successful defence projections, including speculative previews. `cached` counts projection reuse. `garrisons` counts successful reads of a deployed snapshot with its matching active session and live balances. `profiles` counts full profile projections, including fallbacks. Divide `garrison_bytes` and `profile_bytes` by their respective counts for average input sizes. Those byte totals cover the selected JSON fields only. They exclude the candidate query, bot balance lookups, unsuccessful attempts and database overhead.

Ordinary matchmaking first tries unvisited opponents at the same level. If that fails, one query ranks new bases within two levels by distance and then rotates previously seen bases by oldest visit. Its shortlist holds up to 48 candidates to allow for unusable bases and busy bots. Wider searches and occasional distant previews keep separate rules. Display names are looked up for shortlisted candidates.

After an ordinary opponent preview commits, the server can prepare another candidate from the saved level, honor, revision and current opponent ID. The worker skips the attempt if there is no idle connection. Prepared entries expire after eight seconds. Reuse requires the same attacker revision and prior opponent, plus a fresh check of the target row version, truce, cooldown and availability. For a prepared bot, the foreground transaction locks the wallet before rechecking the target version, even when the layout came from the cache. A busy wallet or a changed version triggers the ordinary search. Bot previews read production rates and balances together. Loot reservation uses the authoritative wallet inside the foreground transaction.

The API checks each cached profile against its PostgreSQL row version. The cache holds at most 16 profiles. Profiles up to 8 MiB share a 16 MiB budget and profiles above 8 MiB through 32 MiB share 48 MiB. Larger profiles still load from PostgreSQL. Budgets use serialized sizes. Measure resident memory separately because decoded actions and their indexes can occupy more space.

Collect these PostgreSQL counters at the start and end of equal windows. Normalize by completed raid steps and record the reset timestamps alongside the measurements.

```sql
SELECT now(), pg_current_wal_lsn(), wal_bytes, wal_records, stats_reset FROM pg_stat_wal;

SELECT relname, n_tup_ins, n_tup_upd, n_tup_hot_upd, n_dead_tup, autovacuum_count
FROM pg_stat_user_tables
WHERE relname IN ('game_profiles', 'player_presence', 'active_raids', 'raid_replays', 'raid_replay_steps')
ORDER BY relname;
```

### Defence and counterattacks

A player can defend while online, editing the base, viewing a replay or fighting elsewhere. Matchmaking uses the last saved layout. A normal incoming battle reserves a human target for up to 45 minutes, ending sooner on settlement. A preview alone does not reserve a target. The two-hour cooldown applies to each attacker and target pair. Different attackers may fight independent copies of one bot at the same time. Each preview reserves loot from the same bot wallet.

On entering combat, the server stores the home formation and session identifier in `game_profiles.defence_snapshot`. This nullable field is separate from the save and the counterattack snapshot. The lookup ignores stale sessions and falls back to the current formation for battles started on older servers. At matchup the server reads the current wallet and calculates the glory stakes. Settlement deducts at most the current balance of each resource. Leaving combat clears the copy. Starting a normal raid still ends the attacker's own truce.

Presence reports the profile revision. A connected client fetches a newer profile and applies it on the idle home map. The server checks active attacks and truces again at deployment. Defeat grants eight hours of protection. The leading replay button in Defences appears only for archived fights. The recovery button requires actual losses and an invader snapshot captured at battle start. Cancelling deployment preserves the attempt. Starting combat within the 16-hour counterattack window consumes it. Counterattacks use the invader’s purchased plots as captured at the start of the original attack. Open raids, replays and snapshots without an ownership map keep their recorded perimeter.

A counterattack pays once at settlement. One, two and three stars return 50%, 80% and 100% of the original losses respectively, rounded down per resource. Defeat pays nothing. The original attacker keeps their resources and neither side exchanges glory. Three-star victories still advance the crate. Previously opened arenas keep their [saved tariff](../config/balance/PVP.md).

Automated raids are off by default. The server embeds checkpoints from `server/models/attack-evo18-p3-v9/` and verifies their SHA-256 digests at load time. The bot deploys its own roster on legal landing cells. Evo18-P3-V9 uses the attack policy and position value network with 32 simulations per decision. Search history is private to the raid.

The [automated raid simulator](../server/src/auto_raid/mod.rs) allows 30 seconds and 256 regular commands after opening the raid. Deployment, Start, dialogue, paid moves, attacks and closure all count. Free Hyena moves and skips count only toward the overall limit of 384 commands. If a volley would leave too little room for the full maneuver queue and one closing command, the bot closes the raid before firing. The last available combat command banks the stars earned so far or surrenders at zero stars. Pending dialogue takes precedence. The server discards a simulation that times out or fails to reach a result. Human attacks use a [45-minute combat timer](../shared/src/interface/mission_resume.rs) starting at deployment confirmation.

From 0.7.5 the existing `attack-evo18-p3-v9` setting selects `attack-evo18-p3-v9-hyena-v1`. The latter name can also be set explicitly. This revision uses `hyena-v1.json` in search and when choosing each free move or skip. To restore the original movement rule, set `WARZONE_PVP_ATTACK_MODEL=attack-evo18-p3-v9-classic` and restart the API. Both variants follow the same battle rules. The replay stores the resolved revision in `raid_replays.attacker_ai`.

For the 0.7.6 trial, add these settings to the API environment and restart the service. They preserve the existing Evo18 worker switch and schedule. Leave both worker variables unset where automatic attacks are disabled.

```env
WARZONE_PVP_DEFENCE_TRIAL=spatial-v1
WARZONE_PVP_SIEGE_PERCENT=0
WARZONE_PVP_ATTACK_TRIAL=spatial-v1
```

With the worker enabled, each raid independently draws Evo18 with Hyena v1 or `attack-spatial-707-v1` with equal probability. The spatial policy uses 32 simulations for the first paid command and 256 for the second. On the second command it can compare the network proposal and search choice by forecasting a fixed Mini response on private copies. Evo18 handles deployment, free maneuvers and later commands. The draw is independent of the [defence trial](pvp-replays.md#garrison-ai). An explicit Classic or spatial revision conflicts with the attack trial. For a fixed revision, unset the trial first. Alternatively, an enabled worker can select the same split directly with `WARZONE_PVP_ATTACK_MODEL=spatial-v1`.

Check `PvP trial simulation` in the API log for both assignments, simulation duration and failures. The replay report counts recorded raids. A simulation failure or a conflict at settlement can leave no replay. To stop the trial for new raids, remove the trial settings, restore the previous defence settings and restart an API that can resume both defenders.

To enable scheduled attacks set both variables in the server environment and restart the API.

```env
WARZONE_PVP_AUTO_RAIDS=1
WARZONE_PVP_ATTACK_MODEL=attack-evo18-p3-v9
```

To disable the worker unset both variables and restart the API. Unknown model names fail at startup. The worker considers one pair at a time and skips new accounts and players inactive for seven days. The presence cutoff applies to this worker only. The defence trial is independent.

The worker waits at least 16 hours after a human attack and 24–28 hours after a bot attack. It checks both starts and settlements. The defender and the time of the previous bot raid determine the extra wait, so repeated polls and the locked check before settlement agree. Set `auto_raid_bot_jitter_ms` in [raid.yml](../config/balance/server/raid.yml) to zero for a fixed bot cooldown. A truce, another raid or an unavailable opponent can delay the next attack further.

### League rules and bots

The first week uses version 8. At startup the server settles expired weeks under their pinned rules before upgrading an open legacy week. This preserves points, deadline and gold bonus. Bronze, Silver and Gold start at 2,000, 6,000 and 10,000 weekly points. Ranks 1–50 receive the upper tier, followed by the lower tier from 51. The gold bonus alternates between Sergeant Skalov (v8) and Fast Zombie (v9). In test mode, `warzone-pvp --activate-test-season-rules` applies the initial version to the current test week while preserving points and its deadline.

Energy cans supplement the existing weekly rewards. Each small can restores up to 30 energy. A full can refills the bar when used.

| League | Places 1–50 | Place 51 onward |
| --- | --- | --- |
| Bronze | 1 small can | None |
| Silver | 1 full can | 1 full can |
| Gold | 3 full cans | 3 full cans |

Version 16 generates 720 opponents across levels 5–40. Each level has four equal difficulty tiers of five bases. Slots 0–3, 4–7, 8–11 and 12–15 keep the four procedural styles. Slots 16–19 add one player layout per tier. The Foreign Ministry can appear from level 8 with a 20%, 40%, 60% or 80% chance according to tier. It does not activate a truce.

Prepare a private JSON array of at least 144 distinct layouts. Each entry contains only `level`, `plots` (owned expansion IDs) and `entities` (arrays of archive type, x, y and direction). Archive coordinates include the 16-cell offset. Keep one headquarters and a garrison per layout. Exclude names, account IDs, object IDs, balances and event history. The generator rejects unknown fields. Keep the export and generated profiles outside version control.

The generator assigns each layout once, preferring the same level and using nearby levels when needed. It preserves building and troop positions where possible, clears owned territory and adjusts the garrison to the tier and legal progression. The minimum number of owned plots grows with level and difficulty. The generator removes unneeded plots, restores their natural obstacles and checks troop access. The same purchased plots define the scouting outline and the three-cell deployment strip for all opponents. Water splits the strip into separate dry runs. A headquarters near the boundary can be within range on the first turn. This change applies to new searches without a bot refresh. Nicknames come from a separate local dictionary.

During generation, the headquarters needs at least one cell of purchased land on every side. The generator keeps those plots when trimming unused land. The harvester can move with its field after garrison placement, provided all squads remain accessible and the existing defence requirements are met. These layout changes take effect only when a new pool is generated and imported.

A moved crystal field stays in the profile with its original identity. Raid snapshots include a field position only if it differs from the original terrain. Before deployment, back up the database. Once a player or an imported bot moves a field, earlier builds reject that profile. Use a rollback build with field support or restore a consistent database backup during maintenance.

Generate and review profiles locally without database access. A reviewed pool belongs to the exact scene digest used to generate it.

```bash
CARGO_TARGET_DIR=target/server cargo build --release --locked --manifest-path server/Cargo.toml
target/server/release/warzone-pvp --generate-bots --layouts .local/layouts.json --output .local/bot-preview
target/server/release/warzone-pvp --generate-bots --from .local/bot-preview --apply
```

Use `--levels 5,10,14,21,25,40` to preview a subset. Without `--layouts` or `--from`, the preview contains only the sixteen procedural slots per level. Import requires all twenty slots at each selected level. It validates the profiles and opens a test raid against each one before writing to the configured database.

For an existing pool add `--refresh` to the import command. This replaces older generated profiles, updates bot nicknames and fills new slots in one transaction per level. When upgrading a pool older than version 15, the importer raises the previous gold cap by 25% and fills the gold balance once. New bots use an increased production and training budget. The version 16 land refresh preserves the balances, capacities, production rates, remainders and production clock of existing version 15 bots. Raids continue to reserve one tenth of the current balance, rounded down to whole coins. Fuel and iron retain the usual tier rules.

The first import of an existing pool without a review record requires `--refresh`. The importer compares the reviewed summary and battle layout, including upgrades and budget, independently of construction dates. Repeating an unchanged import leaves wallets and account progress intact. A changed budget accrues production at the previous rate through the refresh time. Install a changed map before importing its reviewed layouts.

Check the deferred list for active raids, reserved loot or balances above a proposed lower capacity. Rerun the same reviewed import after those raids finish or the excess has been spent. `tools/pvp/pvp_bots_smoke.py` exercises an imported pool in an isolated test database.

## Player activity and surveys

### Running the reports

Run these queries against the game database with a read-only role. The report dates are completed calendar days in Moscow. The default windows are 7 days for raids and 60 for player activity.

```bash
psql "$WARZONE_DATABASE_URL" -X -v days=7 -v tactics=1 -v army=1 < tools/pvp/pvp_metrics.sql
psql "$WARZONE_DATABASE_URL" -X -v days=60 -v cohorts=1 < tools/pvp/pvp_metrics.sql
psql "$WARZONE_DATABASE_URL" -X -v days=14 < tools/pvp/retention.sql
psql "$WARZONE_DATABASE_URL" -X -v days=90 -v weekly=1 < tools/pvp/retention.sql
psql "$WARZONE_DATABASE_URL" -X -v days=60 < tools/pvp/retention_summary.sql
psql "$WARZONE_DATABASE_URL" -X -v days=60 < tools/pvp/mission_metrics.sql
```

- The daily raid report counts human attackers against all bases, including bots. Divide `attackers_2plus` by `attackers` for the fraction who started at least two raids that day. Durations include pauses. Starts count on the day of deployment even when the outcome arrives later.
- The follow-up table counts each settled raid with a complete observation window. It measures the next raid start within 30 minutes or 24 hours of settlement, split by outcome. Frequent players contribute more observations.
- `cohorts` groups players by the first start in the available replay history. Older results without deployments cannot establish a start date. The earliest groups may include veterans. The ALL rows pool eligible players for each return day.
- `tactics` reads commands for the selected period. `avg_units_first5` counts distinct units given direct orders in the first five tactical turns of raids with at least five turns. Group attacks and skips use a turn without identifying a unit.
- `army` samples up to 300 settled raids by a stable hash of the battle ID. For each raid, divide the number of originally deployed player units given a move or individual attack order by the number deployed. The report averages those fractions within each army size group. A unit without an individual order may still fight in a group attack.

### Measuring return to the game

The production API initializes collection on startup. The existing presence request records at most one row per account and Moscow date in `player_active_days`. Entering play, gameplay actions that renew presence and visible-tab heartbeats qualify, including idle time. Test mode and bots are excluded. Protect these account-linked records like profile data. The reports expose only aggregates.

DAU, WAU and MAU count distinct players over the trailing 1, 7 and 30 days. The collection start date is partial. Longer windows stay blank until they cover full days. Only profiles created after collection starts enter new-player cohorts, on their first active day. D7 measures the fraction active exactly seven calendar days later, including players who skipped intervening days. Blank cells mean the cohort is empty or the observation window is incomplete.

Weekly rows cover complete Monday–Sunday cohorts, labelled by Sunday. DAU, WAU and MAU are measured as of Sunday. Each Dn pools players across the week and requires the whole cohort to have reached day n.

Use `retention_summary.sql` to pool eligible players across the selected days. It excludes the partial launch date and today. Each row gives the first and last eligible cohorts, how many players could have returned, and how many did. Divide the total returns by the eligible count to weight small and large cohorts correctly. A measured 0% means nobody returned. A blank percentage has a reason in `status`. Use a window of at least 31 days for D30.

Compare weeks with similar acquisition and rewards. For a rule experiment, assign the variant per account before play and record that assignment separately. These reports alone cannot attribute a change to the new rule.

### Combat Missions

The server records one row per player and mission from the first deployment with tracking enabled. Its key is the nominal mission date. A catch-up mission can be issued or activated days later. The row contains an internal account key, Moscow calendar dates and flags. Apply the same access protections as for player activity. Test servers and bots are excluded.

`mission_metrics.sql` groups assignments by issue date and shows how many banked missions reached the front of the queue. The next table groups by the day they became actionable. Opening requires a confirmed visit to the dialog. A qualifying raid can progress a mission before the player sees it. Completion means reaching two goals. Manual and automatic payouts use the actual credit date. All counts stop at the end of yesterday.

The last table counts each player once, on the first activation date with a full next day. It requires activity on that date and groups players by whether they opened a mission that day. A visit on the next day counts even without another raid. The comparison is descriptive because players choose whether to open the dialog.

### Preparing Telegram polls

Edit the questions in [survey.json](../tools/pvp/survey.json) and use [survey_after.json](../tools/pvp/survey_after.json) after testing the movement rules. Review locally first.

```bash
python3 -B tools/pvp/telegram_survey.py
python3 -B tools/pvp/telegram_survey.py --only 3,5,9
python3 -B tools/pvp/telegram_survey.py --file tools/pvp/survey_after.json
```

To publish, add `--chat @channel_name --send` to a preview command. Use a numeric chat ID for a private group and optionally `--topic 123` for a forum thread. Give the bot permission to post polls in that chat. The script reads `WARZONE_TELEGRAM_BOT_TOKEN` or prompts privately. It uses [sendPoll](https://core.telegram.org/bots/api#sendpoll) without changing the game webhook.

Each question is an independent anonymous poll. Read counts in Telegram. Individual responses cannot be joined to each other or to accounts. Multi-select percentages may sum to more than 100%.

Keep the local receipts in `.local/telegram-surveys/` on the sending machine. A retry skips matching successful sends for the same campaign, chat, topic and question ID. If delivery is uncertain, check the chat before clearing a pending receipt. Give a deliberate new wave a different `campaign` name.
