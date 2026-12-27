# Public identity and bot names

## Telegram destinations

[Public Telegram names](public/telegram.yml) supply the login bot and default
community chat. Use plain usernames without an `@`, URL, query string or token.
The [compiler](../../tools/identity/telegram_links.py) constructs HTTPS links
for the web page, game and API. The webhook registration tool and PvP login
fixture use the same bot name. Command arguments, friend codes and signed
launch data stay in their handlers.

Rebuild the client, web page and API together when either name changes.
The server's `WARZONE_TELEGRAM_CHAT_URL` override applies only to the chat
button in the Telegram menu. Keep the bot token and webhook secret in the
private server environment.

## Nicknames

[Public limits](public/nickname.yml) count Unicode code points after trimming whitespace.
The web build fills the input limits and resolves `{min_length}` and `{max_length}`
in the nickname hints and errors. The API build uses the same limits for account
updates, nickname searches, imported opponent names, collision suffixes and Telegram
errors. Character checks and the two-digit collision algorithm stay in code.

Ship the web shell and API together when changing a limit. Check existing nicknames
before narrowing the accepted range. A rebuild leaves existing accounts untouched.

Friend invitations and Telegram requests share the [public code format](../../shared/src/online/mod.rs)
in `valid_friend_code`. The API looks up a matching code first, then applies the
nickname limits when searching by name. Changing nickname limits leaves existing
codes usable.

The [bot vocabulary](server/bots.yml) goes into the server build only. Use synthetic
names. Generator v16 uses 60 ordered stems and four ordered prefixes per group.
Replacing or reordering words can change which names the generator assigns to slots.
The assignment algorithm and numeric variants live in
[generator.rs](../../server/src/bots/generator.rs). Updating this file alone leaves
installed bot names intact. Refreshing existing opponents requires a separate
generator version and a reviewed import.

Run these checks from the repository root.

```sh
python3 -B tools/identity/nickname.py
python3 -B tools/identity/telegram_links.py
python3 -B -m unittest discover -s tools/identity
python3 -B -m unittest discover -s tools/pvp -p test_telegram_destinations.py
python3 -B -m unittest discover -s tools/build -p test_web_locales.py
python3 -B -m unittest discover -s tools/locales -p test_telegram.py
npm --prefix web test
cargo test --locked --workspace --lib friend_codes_keep_the_original_url_safe_format
CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml nicknames_are_unique_and_acceptable_for_all_slots
CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml public_bot_links_and_addressed_commands_share_one_identity
```

With `WARZONE_DATABASE_URL` pointing to a test PostgreSQL database, check that
the code takes precedence over another player's nickname.

```sh
CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml friend_lookup_prefers_codes_and_falls_back_to_nicknames -- --ignored
```
