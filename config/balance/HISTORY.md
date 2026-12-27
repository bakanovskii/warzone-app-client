# Historical order terms

The [release manifest](manifest.yml) identifies the current rules. Each new construction site also records its own `buildRules` identifier and one-based `buildCopy` at purchase. The server calculates both values. The client requests a building type and placement. A cancellation supplies the order identity. Neither command can request a particular tariff.

The purchase receipt holds the actual debit. The site stores its total duration. Validation checks both against the same copy tier in the archived tariff, even after selling another building or changing prices. The order also retains its cancellation eligibility, refund rate, completion bonuses, resource exchange for construction top-ups and speedup curve. The current level cap and existing engine rounding rules still apply. The refund is rounded down for each currency.

Profiles without either new field use the original tariff and the older receipt checks. A partial pair, unknown version or invalid debit on a new order fails validation. The fields travel in the existing saved entity and delta formats. This change requires no SQL migration or profile rewrite.

## Reading the filenames

Each [construction file](history/construction/) is an immutable settlement ruleset. Its filename is the full SHA-256 digest of the canonical terms after resolving English aliases to numeric IDs. The digest is stored in `buildRules`. The catalog revision labels the release for humans. A release can reuse an existing tariff, and a single release can settle orders under several tariffs.

| Filename prefix | Format | Purpose |
| --- | --- | --- |
| [ec00a98d](history/construction/ec00a98d2aaa83420ee462911239e7148d68b95d1a5c7b2819847e6ad633ad26.yml) | 1 | Original terms for unmarked sites and the first marked sites. The evaluator preserves the original ban on cancelling the Academy, Research Centre and Hospital. |
| [324f045b](history/construction/324f045b702742b4eb9a7c7e7e4bbc6bfeb990f01cb8be1d76048033b9506f17.yml) | 2 | First explicit `can_cancel` per building. All 17 building policies and amounts match the original terms. |

These files contain no account records, order IDs or purchase logs. Edit the live catalogs, then generate an archive. Never shorten, rename or edit a published file. A digest identifies a ruleset. It grants no permission to use it.

## Release procedure

1. Edit [buildings.yml](shared/buildings.yml), [pricing.yml](shared/pricing.yml) or [base parameters](shared/parameters/base.yml). Run the compiler and inspect the diff.
2. Run `python3 -B tools/balance/compile.py --archive-construction`. Keep the resulting file under [history/construction](history/construction/) in version control. The command leaves existing files intact and creates one file per distinct set of settlement terms. Names, UI text, purchase limits and unrelated balance edits have no effect on the identifier.
3. Update the reviewed release manifest. Run `python3 -B tools/balance/compile.py --check-release --diff "$previous/config/balance"` with the previous checkout. This verifies archive contents, checks that the original and new tariffs exist and detects removed historical versions.
4. Test validation, cancellation, acceleration and completion against a disposable copy of existing profiles. Retain the matching client, API and database backup for rollback. Older programs can reject later tariffs. A rollback build must retain the archives needed by already accepted orders.

Local builds include the active tariff automatically so experiments can run before publication. Keep test accounts separate. If an experiment creates long-lived orders on a shared test stand, retain that tariff in its checkout before changing the rules again.

## Orders and sales

The game stamps `orderRules` on the receipt that creates a paid job or records a direct purchase or sale. Clients cannot select the ruleset on a command. Old production receipts without a stamp use the initial [production archive](history/production/). The build includes the current terms and all retained versions. Only the digest enters the journal. New and old orders can coexist on the same account.

| Operation | Terms retained |
| --- | --- |
| Harvesting, refining and training | Inputs, recipe modifiers applied at start, duration, output, probability rules and XP |
| Research and Academy | Input prices, unlock or instant purchase, duration and refundable amounts |
| Treatment | Unit prices, level bands, recovery duration and acceleration |
| Shop | Entity purchases, access price curves, slot counts, sale prices and fallback coefficient |
| Acceleration and top-ups | The original job's exchange rates, curve and material components |

A forced timer points back to its paid start. A top-up uses the immediately following purchase. A cancellation and a restart in the same second have different journal sequence numbers. Inventory space, territory, display names and the effects of completed upgrades remain live. Old factory and trooper price corrections apply only to unversioned receipts.

Production archive schema 1 uses the original inclusive roll over 101 outcomes. Schema 2 uses whole percentages. The receipt that started a job selects the roll, including after acceleration or a delayed collection. Recipe IDs can appear in both schemas. Keep the schema 1 archive for unmarked jobs.

## Plots, building repairs and missions

Each `orderRules` identifier is interpreted in the domain of its receipt. A purchase cannot refer to an arbitrary archive from another operation.

* [Property](history/property/) retains nominal plot prices, coin conversion, discount, building repair duration and repair XP. Both currencies and a mixed payment use the same conversion and rounding order. A repair completion follows the start even if the configuration changes before the timer expires. The map, ownership checks and current purchase eligibility remain separate.
* [Campaign](history/campaign/) retains the deployment minimum, energy per action, mission awards, bonus policy, destruction drops, boost parameters and movement XP. A `mission_open` receipt selects the schedule once. Schema 1 used one energy per action. Schema 2 stores the configured cost. The refill prompt, action preview and committed debit read the same schedule. Release checks reject a level cap below the cost of any retained schedule. Review open missions and migrate them explicitly before retiring an unaffordable schedule. Online raids share movement XP and keep their separate [PvP terms](PVP.md). Scene identifiers, objectives, paths and geometry still come from the matching pack.
* Unstamped receipts resolve to their domain’s original terms. Full-price land purchases and older discounted receipts keep their generation-specific checks. Unknown versions fail validation. No player data or individual orders go into these files.

Generate all archives together after reviewing changes. A table shared by several operations can affect more than one file. Repeating the command keeps identical archives intact.

```sh
python3 -B tools/balance/compile.py --archive-all
python3 -B tools/balance/compile.py --check-release --diff "$PREVIOUS_BALANCE_DIR"
```

## Compatibility boundaries

[Raids](PVP.md) record combat and reward versions separately. A combat version can detect incompatible changes. To resume an incompatible simulation, retain its evaluator or allow existing battles to finish first. A digest alone cannot reproduce a retired algorithm.

Keep stable IDs and facility associations. Removing a type, moving a recipe to another building or changing the meaning of an ID requires a migration review. Review campaign state, attached profile constants and existing claims separately. Daily objectives and league periods have their own stored terms. When importing a future game-data export, map source IDs to existing identities and test conversion against a disposable database before publication.

## Progression and collection

* [Progression](history/progression/) keeps the tier threshold and payout for an achievement claim. The tractor records a schedule and both possible drops when clearing begins. The completion and bonus receipts use that order. Unmarked receipts use the first published rules and retain support for old per-object delay overrides.
* [Callbacks](history/callbacks/) keep the collection delay for a finished production job, research or academy upgrade. A separate delay starts when an upgrade or research drop appears. The player can pick up that drop immediately. Automatic collection waits for the recorded interval. Both integer-second and millisecond receipts remain readable.
* Run `python3 -B tools/balance/compile.py --archive-progression` or `--archive-callbacks` for changes to those terms. The existing `--archive-all` command covers both. These snapshots are append-only. Check the release against the last published directory using `--check-release --diff OLD_BALANCE_DIR`. Test opening an old save with a pending order, completing it once and loading the result again.
