# PvP development and deployment

## Local testing

Build the web client first. Create a separate PostgreSQL database called `warzone_test`, owned by your local database role.

```bash
CARGO_TARGET_DIR=target/server cargo build --manifest-path server/Cargo.toml --locked
export WARZONE_DATABASE_URL="host=/var/run/postgresql dbname=warzone_test user=$(id -un)"
WARZONE_TEST=1 WARZONE_TEST_RAIDS=1 target/server/debug/warzone-pvp
```

The local web proxy gives each listening port its own session cookie. The Telegram challenge expires after five minutes. A verified game session lasts 30 days. To keep sessions across API restarts, set a persistent private `WARZONE_AUTH_KEY` (at least 32 bytes) in each test API’s environment. Without that setting, a test API generates a new key on startup.

In a second terminal, run `python3 -B tools/serve.py --port 8083 --pvp-port 8091` and open <http://127.0.0.1:8083>. In the Telegram sign-in screen, copy the «Открыть Telegram» link and generate a code for the same browser tab.

```bash
python3 -B tools/pvp_smoke.py --origin http://127.0.0.1:8083 --telegram-code echo --link 'PASTE_LINK'
python3 -B tools/pvp_smoke.py --origin http://127.0.0.1:8083 --db warzone_test
python3 -B tools/pvp_delta_smoke.py --origin http://127.0.0.1:8083
```

The full smoke test expects a fresh test database. Accounts are `alpha`, `bravo`, `charlie`, `delta`, `echo`, `foxtrot` and `golf`.

Run PostgreSQL-backed Rust tests against the separate test database with `CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml -- --include-ignored`.

Set `WARZONE_TEST_BANKNOTES_FLOOR` on a test server to top up a wallet when its profile opens at base. Balances above the floor stay as they are. Credits are saved through the normal resource receipt.

### Compare garrison AI locally

Set `WARZONE_TEST_PVP_POLICY` and `WARZONE_TEST_PVP_VALUE` to the two checkpoints when starting a server with `WARZONE_TEST=1`. The server uses PUCT96 for the garrison in ordinary PvP raids. Use the same build with both variables unset for the rules-based control. Give the instances separate test databases, API ports and browser hostnames so their saves and login cookies stay independent.

Seed both test databases with the same fixtures using `tools/pvp_smoke.py --ai-bases`. Log in to each browser instance as `ai-tester` using the test Telegram code command above, then find an opponent. Compare raids against the same base with the same deployment. Set `WARZONE_AI_TRACE=1` to log decisions and point `WARZONE_AI_RECORD` to an existing JSONL file to save the model's positions for analysis.

## Releases

The local helpers live in the ignored `.local/deploy/` directory. On the configured deployment machine, run `bash .local/deploy/deploy_game.sh` for a combined web and API release that preserves the existing opponent pool. The `--maintenance` mode stages both builds before stopping the service and is available for releases that require a migration window. The API and web helpers publish their respective components separately. The PvP helper also imports the reviewed opponent pool.

Publish the full `web/dist/` output, including the service worker. Publish `version.json` last so clients see a complete release.

Reverse-proxy `/api/pvp/*` over HTTPS to the API listener, including `/api/pvp/telegram/webhook`. Configure the service account with `WARZONE_DATABASE_URL`, preserve the existing `WARZONE_AUTH_KEY` on upgrades and leave test mode disabled. Keep the Telegram token and webhook secret in a private file with mode `0600`. Generate the webhook secret with `openssl rand -hex 32`.

To register the webhook, load the private environment file and run `python3 -B tools/telegram_webhook.py https://<public-origin>`. The script verifies the bot before updating its webhook and command hints.

If the production host cannot connect to `api.telegram.org:443`, forward a loopback port through a host that can reach it. Run `ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:18443:api.telegram.org:443 USER@RELAY` as a service on production. Restrict the relay key to the production IP and that one destination. Use the existing SSH server on the relay.

From production, check the tunnel with `curl --connect-to api.telegram.org:443:127.0.0.1:18443 --max-time 10 -sS -o /dev/null -w '%{http_code}\n' https://api.telegram.org/`. Set `WARZONE_TELEGRAM_TUNNEL_PORT=18443` in the private PvP service environment and restart the API. Notification delivery and callback acknowledgements use this socket and still verify Telegram's TLS certificate. Incoming webhooks keep their HTTPS route. Remove the variable and restart the API to use the direct connection again.

If Telegram also times out connecting to the webhook, set `WARZONE_TELEGRAM_LONG_POLL=1` on a single API instance and restart it. Switch the bot to polling with `deleteWebhook` and `drop_pending_updates=false` so Telegram keeps outstanding updates. The API uses the same Bot API connection for `getUpdates` and replies. To switch back, remove the polling setting, restart the API and register the webhook again without discarding pending updates.

See [private PvP replays, migration and rollback](pvp-replays.md) for the battle archive.

### Raid journal compatibility

Stop older API processes before upgrading from a build that predates split raid journals. A live raid may store its action history across `game_profiles.raid_history` and the `actions` array in `game_profiles.state`. The API reconstructs the full history for clients. When rolling back across this schema boundary, fold the split journals back into the full profiles while the API is stopped.

### League rules and bots

The active league rule version is set in `src/online.rs`. New weeks pick up the active version and existing weeks close using their pinned rules. In test mode, `warzone-pvp --activate-test-season-rules` applies the active version to the current test week while preserving points and its deadline.

Generate and review bot profiles before importing them. Preview generation runs without a database.

```bash
CARGO_TARGET_DIR=target/server cargo build --release --locked --manifest-path server/Cargo.toml
target/server/release/warzone-pvp --generate-bots --output .local/bot-preview
target/server/release/warzone-pvp --generate-bots --from .local/bot-preview --apply
```

Use `--levels 5,10,14,21,25,40` to preview a subset. Import uses the configured database and the reviewed manifest. `tools/pvp_bots_smoke.py` exercises an imported pool in an isolated test database.
