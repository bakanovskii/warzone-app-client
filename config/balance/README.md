# Balance catalog

This directory holds the editable balance tables for the current game. A price change needs a YAML edit and a build. The compiler uses the Python standard library and runs without the game, network, IPA or Rust toolchain. Cargo embeds the shared rules into the game library. The API also embeds the server rules. A running process never reads loose YAML.

## Find a value

| File under `shared/` | Contents |
| --- | --- |
| [buildings.yml](shared/buildings.yml) | Construction prices, limits, timers by copy number, completion rewards, shop unlocks, building roles, sale and cancellation policy |
| [shop.yml](shared/shop.yml) | Other shop offers, consumable prices and outputs |
| [land.yml](shared/land.yml), [lifecycle.yml](shared/lifecycle.yml) | Plots, obstacles, repair rewards, sale values and nominal prices |
| [production.yml](shared/production.yml), [workshop.yml](shared/workshop.yml) | Storage, resource contracts, troops, materials, capacity and population |
| [research.yml](shared/research.yml), [academy.yml](shared/academy.yml) | Research and upgrade requirements, costs, durations and modifiers |
| [pricing.yml](shared/pricing.yml) | Resource exchange rates and the single-precision speedup curve |
| [progression.yml](shared/progression.yml), [quests.yml](shared/quests.yml), [achievements.yml](shared/achievements.yml) | Starting wallet, energy, levels, story objectives and awards |
| [missions.yml](shared/missions.yml), [combat.yml](shared/combat.yml), [raid.yml](shared/raid.yml) | Mission gates, drops, base stats and PvP loot |
| [ids.yml](shared/ids.yml) | Saved mission keys, level count, resource keys and the compatibility check on all resolved IDs |
| [parameters/base.yml](shared/parameters/base.yml) | Plot payments and price history, obstacle timers, sale and refund rates, building multipliers, energy hints |
| [parameters/battle.yml](shared/parameters/battle.yml) | Action energy, movement XP, vehicle abilities, rank thresholds, tutorial opponent, loot and search fees |
| [parameters/recovery.yml](shared/parameters/recovery.yml), [parameters/consumables.yml](shared/parameters/consumables.yml) | Hospital, energy cans, truce offers, revenge window and offline purchases |
| [parameters/daily.yml](shared/parameters/daily.yml), [parameters/leagues.yml](shared/parameters/leagues.yml), [parameters/raid_crate.yml](shared/parameters/raid_crate.yml) | Daily objectives and rewards, league and three-star payouts |

Only the API uses [raid policy](server/raid.yml), [bot generation](server/bots.yml) and [events](../events/README.md). Edit bot composition by unit name under `bot_*_opening` and `bot_*_signature`. Each list accepts one to seven distinct trainable types. Changing a policy affects newly generated bases. Existing bot wallets and layouts keep their stored values until explicitly refreshed. Existing league weeks retain their reward schedule and thresholds. Older weeks use their historical thresholds.

## Edit an existing rule

For the vehicle factory, open [buildings.yml](shared/buildings.yml) and find `buildings.vehicle_factory`. Edit `cost.playMoney` for its coin cost. The compiler derives the shop card and nominal coin price. The independent sale table and per-copy multipliers retain their own meanings. The second factory takes its duration in seconds from `times."2"`.

This excerpt from [academy.yml](shared/academy.yml) adds one health point to the trooper for one reagent. Keep the rest of the catalog when editing.

```yml
---
schema: 1

ids:
  upgrades:
    trooper_health_1: 11000

upgrades:
  trooper_health_1:
    seconds: 420
    unlock_price: 70
    parents: []
    research: []
    cost: {}
    items:
      reagent: 1
    modifiers:
      - kind: item
        targets:
          - trooper
        values:
          health: 1
```

### Writing rules

* Use UTF-8 and the `.yml` extension. Put `---` alone on the first line. Use a single root mapping per document. Keep `schema: 1` in the shared catalogs and release manifest. Parameter files use the schema from [types.json](../../tools/balance/types.json).
* Indent with two spaces per level. Write every nonempty mapping and sequence as a block. Start each list entry with `- `. Only `[]` and `{}` may appear inline. Keep list order, especially for level bands, upgrade paths and reward rolls.
* Keep keys unique. Use simple identifiers with letters, digits and underscores starting with a letter. Use lowercase English snake_case for aliases. Keep comments in English. Names are case sensitive. Put free text, string counts and numerical keys such as `"2"` in double quotes. Use numbers, `true`, `false` and `null` without quotes. Some reward counts accept `"max"` and use strings even for numbers.
* Use a space before a trailing `#` comment. The reader accepts a restricted YAML subset. Avoid tabs, anchors, tags, merge keys, multiline strings and multiple documents.
* Keep resource names `playMoney` (coins), `realMoney` (banknotes), `fuel` and `iron`. Check units before editing. Durations may use seconds, milliseconds or hours. A weight is relative, while a crate outcome uses a percentage. Keep the chances in [raid_crate.yml](shared/parameters/raid_crate.yml) at 100 in total.
* Change values in place. Keep IDs stable for saves, asset bindings and replays. A new asset, ability or formula also needs engine support.

### References

Declare each domain once in the owning file under `ids`. Use the name everywhere else. A file that only references other catalogs needs no local copy. The compiler reads all declarations before resolving references. Use `null` for an absent optional link, `[]` for no parents and `{}` for no item cost.

[ids.yml](shared/ids.yml) links the mission keys used by saves to the English names in [missions.yml](shared/missions.yml). The [compiler](../../tools/balance/registry.py) derives numeric keys from each owning catalog and includes retired quests. Its fingerprint covers the order of numbers in each `ids` declaration, the set of records in each table and the saved mission keys. This catches accidental swaps of two valid numbers. You can rename an alias and all its references together, reorder gameplay rows or edit prices without changing the fingerprint. Preserve the order of declarations under `ids`. If you intentionally change the roster, review existing saves, assets, replays and archived orders before accepting the new fingerprint reported by the compiler.

| Fields | Source of names |
| --- | --- |
| `unit`, combat `ability`, unit targets | [combat.yml](shared/combat.yml) |
| `entity`, buildings, owners of production queues | [buildings.yml](shared/buildings.yml) |
| `item`, `items`, special drops and decorations | [shop.yml](shared/shop.yml) |
| `research`, upgrade `parents` | [research.yml](shared/research.yml), [academy.yml](shared/academy.yml) |
| Production recipes, training recipes, modifier `targets` of kind `recipe` | [production.yml](shared/production.yml), [workshop.yml](shared/workshop.yml) |
| Plots and obstacles | [land.yml](shared/land.yml) |
| Mission and research `parent`, quest `parents` | The current domain. Quest exercise `target` follows the exercise kind. |

Numbers in `levels` and `times` are levels and copy numbers. The list `archived_quests` preserves IDs of removed records for old saves. The API can compile its private rules by themselves, so [bots.yml](server/bots.yml) declares the units it uses. The release check compares their names and IDs to the shared catalog.

## Building roles

The `ids.buildings` dictionary supplies the named facilities used by construction, healing, research, upgrades, quest navigation and menus. Keep those role names and numeric identities stable. [The compiler](../../tools/balance/names.py) resolves them before it emits the Rust constants. A release diff rejects a change of role or mercenary source that needs a save migration.

The `facilities` section in [buildings.yml](shared/buildings.yml) lists sale exclusions, construction cancellation exclusions and the ordinary building behind each mercenary variant. The headquarters, harvester and crystal fields must remain protected because the save format has no valid sale for them. Additional sale restrictions take effect for new sales. A change to `blocked_cancellations` creates a new set of [construction terms](HISTORY.md). A mercenary variant uses the source artwork. Its explicit catalog rows control prices, stats, production, sales and repairs. Review both variants when changing common gameplay.

## Validate changes

From the repository root, copy the old directory before editing if you want to compare two versions.

```bash
old=$(mktemp -d)
cp -R config/balance "$old/"
python3 -B tools/balance/compile.py
# Edit config/balance/shared/buildings.yml
python3 -B tools/balance/compile.py --diff "$old/balance"
python3 -B tools/balance/test_balance.py
```

Run with `--scope shared` or `--scope server` to validate either set independently. The diff compares resolved records, so a consistent rename leaves the balance unchanged. It flags sets of terms that affect paid jobs, claimable rewards, existing bots or combat replays. Use a copy from the same schema generation. The diff cannot inspect individual player saves. To track down a bad reference, look up its domain above and check the exact name in the declaration and every use. Cargo checks additional engine constraints.

## What manifest.yml does

[manifest.yml](manifest.yml) stores the reviewed revision and the two expected hashes of the resolved rules. `--check-release` and [tools/check.py](../../tools/check.py) catch edits that were never reviewed. Changing comments, formatting or the order of mapping keys leaves these hashes unchanged. Keep the file untouched during experiments.

The compiler discovers the input files itself. Local builds use the current rules. The game and API read compiled data. Publishing the browser client generates [three compatibility fields](../README.md#shared-release-compatibility) in `web/dist/version.json`. Changing the review record alone cannot publish prices or convert existing receipts.

## Compatibility of saved orders

A profile includes receipts, active timers and combat state. An old purchase may be validated again months after the original request. A maintenance window makes a one-time migration possible. Future tariff changes also need a way to resolve the terms that applied when each order started.

| Change | Saved behavior and release check |
| --- | --- |
| Plot payment percentage | The engine converts the nominal price to coins, applies `plot_payment_percent` to each currency and rounds up. Original receipts use full price, v2 uses half price and v3 uses a configured rate. New receipts retain the nominal price, percentage and coin conversion in [property history](HISTORY.md#plots-building-repairs-and-missions). Preserve earlier percentages in `plot_payment_history` for older receipts. |
| Obstacles and achievements | The [progression archive](HISTORY.md#progression-and-collection) retains clearing delays, reward rolls and claimed achievement tiers. Keep previous durations in `obstacle_clear_history` for legacy receipts. |
| Collection | The [callback archive](HISTORY.md#progression-and-collection) retains the delay from tap to completion, and the automatic pickup time for a finished research or upgrade. |
| Purchased truces | A stored truce is identified by its item ID. The release comparison rejects a duration change for that ID. A new duration needs a new offer and item ID, or an explicit migration of stored purchases. You can change the price for future purchases independently. |
| Energy | A new cap preserves missing energy up to the new maximum. The remaining fraction of a recharge tick scales with the interval, rounding up to the next whole second. |
| Quest objectives | The save key `Q{id}T{index}` identifies the objective by position. The release diff checks the kind, item and recipe filter at each position, including retired quests. Thresholds can change. Migrate saved progress before repurposing slots. |
| Building price or refund | New sites retain the construction ruleset and copy number. A tent bought for 500 keeps its original 250 refund at 50% after a price increase to 550. Archive changed terms before publication. See [order history](HISTORY.md). |
| Paid jobs and shop receipts | [Order history](HISTORY.md) retains the rates used for production, training, treatment, research, upgrades, shop access, purchases and sales. Preserve IDs and facility associations. |
| Production drops | Enter whole percentages from 0 through 100 for output and special item chances. Existing orders keep their saved chance and roll. |
| Campaign destruction drops | Use resources, experience or items. Glory belongs to PvP settlement. The compiler accepts old campaign Glory entries only in historical data. |
| Building repairs | The [property archive](HISTORY.md#plots-building-repairs-and-missions) supplies the original deadline and XP for pending repairs. Test a timer started before the update and settled after it. |
| Battle and campaign | [PvP continuity](PVP.md) pins loot terms and detects incompatible combat rules. The [campaign archive](HISTORY.md#plots-building-repairs-and-missions) preserves rewards and the deployment minimum from mission start. Verify mission identity and map compatibility separately. Run the server migration preview before rollout. |
| Offline bank and rare units | Bank receipt IDs refer to positions in `offline_bank_cash`. Append complete groups of five. Keep each previous rare-unit price in the corresponding `offline_*_price_history` in [consumables.yml](shared/parameters/consumables.yml). The release diff rejects removal or replacement. |
| Construction and inventory rewards | Each successful construction roll credits its archived amount once. Falling icons display the receipt. An absent inventory stack starts at zero and receives the full grant. Completed receipts remain unchanged. |
| Direct material purchases | A purchase records its production ruleset. Validate its debit against that version when recipes, timers or exchange rates change. Purchases without a version use the original production terms. |

The two history lists in [base.yml](shared/parameters/base.yml) are append-only. Preserve the first values of 50 and 5. Before replacing a custom value, append it to the matching history if missing. The first switch from the original terms needs no extra entry. The compiler checks the initial values. Passing the previous directory with `--diff` also detects missing outgoing terms and removal or reordering of historical entries.

The prepared asset pack supplies art, layout bindings, map geometry and story structure. The checksum of the original scene identifies saves. The [language catalogs](../locales/README.md) supply current display text. Rust implements the algorithms, rounding, authorization and legacy receipt formats. The native `every_named_catalog_row_matches_the_prepared_scene` test checks the rows that bind to pack data, including the separately generated offline offers.

## Release

1. Inspect the diff. Test old profiles, paid access, cancellation, running jobs, ongoing battles, pending rewards and replays against a disposable database. Some old receipts are still checked against current costs, times and modifiers. Before changing such terms, add a versioned historical lookup or a save migration, and test rollback. Editing a manifest alone cannot migrate a receipt.
2. Generate [archived terms](HISTORY.md) with `python3 -B tools/balance/compile.py --archive-all`. Record the reviewed revision and the two hashes printed by the compiler in [manifest.yml](manifest.yml). Run `python3 -B tools/balance/compile.py --check-release --diff "$old/balance"` using the previous release as the baseline. The standalone `--check-release` in `tools/check.py` checks current hashes, cross-catalog references and published archives. Supply the previous directory to detect removal of an intermediate release. Local experimental builds accept unreviewed changes.
3. Build from the same checkout. With already prepared assets and the web toolchain installed, use `python3 -B tools/build/build.py --web --prepared` and `CARGO_TARGET_DIR=target/server cargo build --locked --release --manifest-path server/Cargo.toml`. A fresh machine still needs the [art preparation step](../../README.md). Never regenerate the pack to apply a balance change.
4. Follow the [release procedure](../../docs/pvp.md#releases). Use a mandatory update for shared changes. Publish the exact web manifest last. The API checks its balance hash against the compiled library and rejects missing or mismatched signatures. The web builder reads the hash from the embedded runtime even in a shell-only release. Keep a matching API, web build and database snapshot for rollback. Older executables may reject a newly introduced receipt format.
