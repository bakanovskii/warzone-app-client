# PvP development and deployment

## Local testing

Build the web client first. Create a separate PostgreSQL database called `warzone_test`, owned by your local database role.

```bash
CARGO_TARGET_DIR=target/server cargo build --manifest-path server/Cargo.toml --locked
export WARZONE_DATABASE_URL="host=/var/run/postgresql dbname=warzone_test user=$(id -un)"
WARZONE_TEST=1 WARZONE_TEST_RAIDS=1 target/server/debug/warzone-pvp
```

The local web proxy gives each listening port its own session cookie. The Telegram challenge expires after five minutes. A verified game session lasts 30 days. To keep sessions across API restarts, set a persistent private `WARZONE_AUTH_KEY` (at least 32 bytes) in each test API’s environment. Without that setting, a test API generates a new key on startup.

In a second terminal, run `python3 -B tools/web/serve.py --port 8083 --pvp-port 8091` and open <http://127.0.0.1:8083/>. To test signup, use a private browser window, select **Играть** and **Открыть Telegram**, and copy the `t.me` link from the tab that opens. Use that link to generate a code and enter it in the game tab. The game opens directly. To name the new base, open **Друзья** in the game and use the edit button next to your nickname.

```bash
python3 -B tools/pvp/pvp_smoke.py --origin http://127.0.0.1:8083 --telegram-code new --link 'PASTE_LINK'
```

`new` creates a fresh test identity for each login. Use `echo` or another named fixture to return to the same test base. The code generator uses the test API’s simulated Telegram webhook and works without a bot token.

Run the full PvP smoke tests with a fresh test database. Accounts are `alpha`, `bravo`, `charlie`, `delta`, `echo`, `foxtrot` and `golf`.

```bash
python3 -B tools/pvp/pvp_smoke.py --origin http://127.0.0.1:8083 --db warzone_test
python3 -B tools/pvp/pvp_delta_smoke.py --origin http://127.0.0.1:8083 --db warzone_test --draft
```

With this disposable test server running, run `WARZONE_WEB_URL=http://127.0.0.1:8083/ node web/tests/browser_smoke.mjs` to check Telegram sign-in, online game startup and relaunch with cached assets. The script uses the `echo` Telegram fixture by default and requires Node 22+ and Chromium.

Run PostgreSQL-backed Rust tests against the separate test database with `CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml -- --include-ignored`.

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

The direct Skalov grant works once per profile. Silver top 50 gives a Zombie and 50 banknotes. Gold top 50 gives a Zombie, Skalov and 100 banknotes. Owners of Skalov receive Mercenary Troopers and 25 extra banknotes in his place. Test awards use the open week’s reward schedule and leave league standings unchanged.

Each `--grant-zombies` request adds one Zombie and one Fast Zombie together. The pair stays in the queue until both units fit on the base. This grant leaves banknotes and league rewards unchanged. With `WARZONE_TEST_RAIDS=1`, the `alpha` fixture also receives a starting pair once per profile.

### Trigger a single test defence

Set `PGHOST` to the local test PostgreSQL socket directory and `PGPORT` to its port. Use the same server binary and pack as the test API. The defaults are `target/server/debug/warzone-pvp` and `assets/pack`. Override them with `WARZONE_PVP_BINARY` and `WARZONE_PACK` when needed.

```bash
python3 -B tools/pvp/pvp_smoke.py --db warzone_test --bot-attack "$ACCOUNT"
```

This runs one test battle immediately with a randomly selected bot using the registered Evo18-P3-V9 attacker. It bypasses the truce and matchmaking cooldown for this request. It can change the test profile’s resources, protection and league score. Finish active raids first. Reload the base and open Defences to watch the replay. A loss with loot offers revenge. The command does not change the running server's schedule.

### Compare garrison AI locally

Set `WARZONE_TEST_PVP_POLICY` and `WARZONE_TEST_PVP_VALUE` to the two checkpoints when starting a server with `WARZONE_TEST=1`. The server uses PUCT96 for the garrison in ordinary PvP raids. Use the same build with both variables unset for the rules-based control. Give the instances separate test databases, API ports and browser hostnames so their saves and login cookies stay independent.

Seed both test databases with the same fixtures using `python3 -B tools/pvp/pvp_smoke.py --ai-bases --db warzone_test`. Log in to each browser instance as `ai-tester` using the test Telegram code command above, then find an opponent. Compare raids against the same base with the same deployment. Set `WARZONE_AI_TRACE=1` to log decisions and point `WARZONE_AI_RECORD` to an existing JSONL file to save the model's positions for analysis.

## Releases

The local helpers live in the ignored `.local/deploy/` directory. On the configured deployment machine, run `bash .local/deploy/deploy_game.sh` for a combined web and API release that preserves the existing opponent pool. The `--maintenance` mode stages both builds before stopping the service and is available for releases that require a migration window. The API and web helpers publish their respective components separately. The PvP helper also imports the reviewed opponent pool.

Publish the full `web/dist/` output, including the service worker. Publish `version.json` last via an atomic rename. The API reads this file on each profile, action, presence and nickname request. Set `WARZONE_WEB_VERSION` to the live manifest path when the web root and API working directory differ. The default is `web/dist/version.json`. In production, the fallback is `version.json` next to the executable. The deployment helpers install this copy at `/srv/warzone/version.json`. Keep both copies identical on rollback. A missing or invalid production manifest blocks gameplay with HTTP 503. A test API started before the first local web build can run without the default file until it first appears.

Builds require an update by default. For compatible web changes only, use `python3 -B tools/build/build.py --web --soft-update` (or `--web-shell-only --soft-update` for the shell). Start with the previous published `web/dist/version.json`. The build retains the previous ID and compatible IDs until the next mandatory release. The local `deploy_web.sh --soft-update` helper checks that the previous manifest matches the live release. Use a mandatory combined release for gameplay or API changes.

Forward `X-Warzone-Build` in both directions, including on 204 and 426 responses. Clients send the ID embedded in the loaded page. An unknown or missing ID gets HTTP 426 before profile changes. An accepted older ID gets the current version in the response header. The 25-second presence check also runs on visibility and connection recovery. Older clients without the update handler need one manual reload.

On localhost, open `/?update=required`, `/?update=soft` or `/?update=retry` to preview a dialog. The settings menu also offers previews on loopback or after a test API response with `X-Warzone-Test: 1`. Previews do not trigger navigation or exempt the client from real version checks.

Reverse-proxy `/api/pvp/*` over HTTPS to the API listener, including `/api/pvp/telegram/webhook`. Configure the service account with `WARZONE_DATABASE_URL`, preserve the existing `WARZONE_AUTH_KEY` on upgrades and leave test mode disabled. Keep the Telegram token and webhook secret in a private file with mode `0600`. Generate the webhook secret with `openssl rand -hex 32`.

The bot's Play button opens its `warzone` direct-link Mini App. Point this App at the same HTTPS origin as the browser client and PvP API. Mini App login verifies the launch data with `WARZONE_TELEGRAM_BOT_TOKEN` locally and uses the existing Telegram account. Set `WARZONE_TELEGRAM_CHAT_URL` to override the community link on the bot's welcome photo.

To register the webhook, load the private environment file and run `python3 -B tools/pvp/telegram_webhook.py https://<public-origin>`. The script verifies the bot before updating its webhook and command hints.

If the production host cannot connect to `api.telegram.org:443`, forward a loopback port through a host that can reach it. Run `ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:18443:api.telegram.org:443 USER@RELAY` as a service on production. Restrict the relay key to the production IP and that one destination. Use the existing SSH server on the relay.

From production, check the tunnel with `curl --connect-to api.telegram.org:443:127.0.0.1:18443 --max-time 10 -sS -o /dev/null -w '%{http_code}\n' https://api.telegram.org/`. Set `WARZONE_TELEGRAM_TUNNEL_PORT=18443` in the private PvP service environment and restart the API. Notification delivery and callback acknowledgements use this socket and still verify Telegram's TLS certificate. Incoming webhooks keep their HTTPS route. Remove the variable and restart the API to use the direct connection again.

If Telegram also times out connecting to the webhook, set `WARZONE_TELEGRAM_LONG_POLL=1` on a single API instance and restart it. Switch the bot to polling with `deleteWebhook` and `drop_pending_updates=false` so Telegram keeps outstanding updates. The API uses the same Bot API connection for `getUpdates` and replies. To switch back, remove the polling setting, restart the API and register the webhook again without discarding pending updates.

See [private PvP replays, migration and rollback](pvp-replays.md) for the battle archive.

### Raid journal compatibility

Stop older API processes before upgrading across the raid journal or AI state schema boundaries. The API reconstructs snapshots with the full history. Version 1 deltas and full snapshot responses remain compatible.

For a rollback across either boundary, stop the API and run the new binary with the same database configuration. The command materializes split profiles and copies active AI state into the replay rows used by the older binary.

```bash
target/server/release/warzone-pvp --checkpoint-raids
```

### Optional profile history archive

The binary defaults to archiving off. Production enables `WARZONE_PROFILE_ARCHIVE=1` in a persistent systemd service override. Deploying a new binary preserves the override. A fresh host needs its own setting. Before enabling it, run the preview below, verify a database backup and check free space for both the original profiles and the archive.

After restarting the API, verify the flag in the running process and check that PostgreSQL has created `profile_action_archive`. The table can be empty until the first eligible session. Check the count with `SELECT count(*) FROM profile_action_archive WHERE NOT restored`. Normal deployments need no bulk migration.

The server checks profiles on open, on return from missions and when crossing a multiple of 512 actions at home. The first checkpoint needs at least 512 live actions. Later checkpoints need at least 512 new actions. Active raids and unfinished missions are skipped. The first eligible request can take longer while the server validates and stores the checkpoint.

The live profile keeps the latest 256 actions and any older records required for validation, including purchases, reward evidence and unfinished jobs. Unknown action kinds stay live. The server checks both versions before saving. Clients still receive the same snapshot and delta formats. Only the server writes the archive.

Run a read-only estimate with the same pack and database settings as the API. The byte counts measure serialized live profiles for eligible changes. They exclude the archive and database overhead.

```bash
target/server/release/warzone-pvp --preview-profile-archive
```

For a one-time migration, back up PostgreSQL, stop the API and run `target/server/release/warzone-pvp --archive-profiles`. Each changed account gets a separate transaction and a new profile revision. A stale client must reload. Include `profile_action_archive` in database backups and apply the same access controls as for `game_profiles`. The first checkpoint keeps a full copy as well as archived actions, so allow extra disk space.

To restore history, unset `WARZONE_PROFILE_ARCHIVE`, stop the API and run `target/server/release/warzone-pvp --restore-profile-archive` with the same server build and pack. The tool merges each batch into the current profile, checks the chain and SHA-256 digests, and validates the result before committing. It keeps later progress and never executes old commands. Restored archive rows stay in the database. Review skipped counts and rerun after busy players finish their battles. A failed account rolls back independently of previously committed accounts.

### Compare multiplayer performance

Record `Server-Timing` from `/api/pvp/profile/action` while exercising ordinary turns, the last turn, the initial search, and the next opponent. `outside_tx` is the combat snapshot and simulation stage. `X-Warzone-Defence-Projection` distinguishes a cached opponent layout from a cold load. `X-Warzone-Preview` identifies an already prepared response for that attacker. Evaluate the search paths separately.

For profile opens, compare `profile` (preparation), `profile_decode` (JSON decoding within preparation) and `response_json` (encoding the snapshot). For actions, `profile_decode` is part of `raid_load` during speculative raid simulation or `load` during a locked read. A cache hit skips decoding. These nested timings overlap. Measure transfer time at the proxy or browser separately.

Successful requests that take at least 250 ms inside the profile or action handler emit `slow_game_request` with a category and timings. These samples exclude fast requests, so use the full request population for percentiles. For example, inspect the last 15 minutes with `journalctl -u warzone-pvp --since "15 minutes ago" -g slow_game_request`.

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

Presence reports the profile revision. A connected client fetches a newer profile and applies it on the idle home map. The server checks active attacks and truces again at deployment. Defeat grants eight hours of protection. The leading replay button in Defences appears only for archived fights. The recovery button requires actual losses and an invader snapshot captured at battle start. Cancelling deployment preserves the attempt. Starting combat within the 16-hour counterattack window consumes it. A win restores the original losses once.

Automated raids are off by default. The server embeds both files from `server/models/attack-evo18-p3-v9/` and verifies their SHA-256 digests when loading the model. The bot deploys its own roster on legal landing cells. Evo18-P3-V9 selects subsequent commands using the archived attack policy and position value network with 32 simulations per decision. Search history is private to the raid. The replay stores the model name in `raid_replays.attacker_ai`.

To enable scheduled attacks set both variables in the server environment and restart the API.

```env
WARZONE_PVP_AUTO_RAIDS=1
WARZONE_PVP_ATTACK_MODEL=attack-evo18-p3-v9
```

To disable the worker unset both variables and restart the API. Unknown model names fail at startup. The worker considers one pair at a time, skips inactive or new accounts, and requires 16 hours without a human attack and 24 hours without a bot attack, counting both starts and settlements. It rechecks these intervals, protection and profile versions before committing a battle. The presence cutoff of seven days applies to this worker only. The defence trial is independent.

### League rules and bots

The first week uses version 4. At startup the server settles expired weeks under their pinned rules before upgrading an open legacy week. This preserves points, deadline and gold bonus. Bronze, Silver and Gold start at 2,000, 6,000 and 10,000 weekly points. Ranks 1–50 receive the upper tier, followed by the lower tier from 51. The gold bonus alternates between Sergeant Skalov (v4) and Fast Zombie (v5). In test mode, `warzone-pvp --activate-test-season-rules` applies the initial version to the current test week while preserving points and its deadline.

Generator version 14 varies mercenary barracks, depots and laboratories by difficulty. With the Flash pack, it also places hospitals, medicine crates, gun turrets and a Foreign Ministry from level 8. The Ministry has a 20%, 40%, 60% or 80% placement chance, depending on the difficulty tier. It does not activate a truce. Fence runs replace part of the wire budget. The generator checks connected routes before committing each line. A reviewed pool belongs to the exact scene digest used to generate it.

Generate and review bot profiles before importing them. Each level from 5 to 40 has sixteen slots. Slots 0–3, 4–7, 8–11 and 12–15 form four equal difficulty tiers, for 576 profiles in total. Each tier includes one base of each style. Preview generation runs without a database.

```bash
CARGO_TARGET_DIR=target/server cargo build --release --locked --manifest-path server/Cargo.toml
target/server/release/warzone-pvp --generate-bots --output .local/bot-preview
target/server/release/warzone-pvp --generate-bots --from .local/bot-preview --apply
```

Use `--levels 5,10,14,21,25,40` to preview a subset. Import uses the configured database and the reviewed manifest. For an existing pool add `--refresh` to the import command. This replaces older generated profiles and fills new slots. Each complete level is imported in one transaction. Refreshing reactivates retired slots 8–15. New and refreshed bases start at their gold cap. Fuel and iron still vary by difficulty. Reimporting the same version and seed leaves current balances intact. Check the deferred list for bots in active raids and rerun the same reviewed import after those raids finish. `tools/pvp/pvp_bots_smoke.py` exercises an imported pool in an isolated test database.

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
