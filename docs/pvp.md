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

The direct Skalov grant works once per profile. Silver top ten gives a Zombie and 50 banknotes. Gold top ten gives a Zombie, Skalov and 100 banknotes. Owners of Skalov receive Mercenary Troopers and 25 extra banknotes in his place. Test awards use the initial reward schedule and leave league standings unchanged.

Each `--grant-zombies` request adds one Zombie and one Fast Zombie together. The pair stays in the queue until both units fit on the base. This grant leaves banknotes and league rewards unchanged. With `WARZONE_TEST_RAIDS=1`, the `alpha` fixture also receives a starting pair once per profile.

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

### League rules and bots

The first week uses `ACTIVE_REWARD_VERSION` in `client/src/online/mod.rs` (v2). At rollover, `server/src/seasons.rs` alternates the gold top-ten bonus between Sergeant Skalov (v2) and Fast Zombie (v3). Each week pays out under its pinned rules. In test mode, `warzone-pvp --activate-test-season-rules` applies the initial version to the current test week while preserving points and its deadline.

Generate and review bot profiles before importing them. Each level from 5 to 40 has 16 slots. Slots 0–3, 4–7, 8–11 and 12–15 form the four difficulty tiers, for 576 profiles in total. Preview generation runs without a database.

```bash
CARGO_TARGET_DIR=target/server cargo build --release --locked --manifest-path server/Cargo.toml
target/server/release/warzone-pvp --generate-bots --output .local/bot-preview
target/server/release/warzone-pvp --generate-bots --from .local/bot-preview --apply
```

Use `--levels 5,10,14,21,25,40` to preview a subset. Import uses the configured database and the reviewed manifest. For an existing pool add `--refresh` to the import command. This replaces older generated profiles and fills new slots. Check the deferred list for bots in active raids and rerun the same reviewed import after those raids finish. `tools/pvp/pvp_bots_smoke.py` exercises an imported pool in an isolated test database.
