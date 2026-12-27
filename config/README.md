# Game configuration

Edit these sources and rebuild the affected package. The browser and API run with an immutable set of reviewed inputs. They never accept an arbitrary path or a ruleset supplied by a player.

The [shared library](../shared/src/lib.rs) compiles game rules through [its build script](../shared/build.rs). The [client](../client/Cargo.toml) enables the library's `ui` feature for fonts, HUD artwork and rendering. The [API](../server/Cargo.toml) consumes the same rules without that feature. [Cargo input tracking](../tools/build/config.rs) separates shared inputs from client and server configuration.

| Area | Source | Owner |
| --- | --- | --- |
| Prices, units, progression, rewards | [Shared rules](balance/README.md) | Client and API |
| Orders, timers, achievements, obstacles, plots, repairs and mission rewards | [Order history](balance/HISTORY.md) | Client and API |
| Active combat and loot | [PvP continuity](balance/PVP.md) | Client and API |
| Starting positions, camera, overlapping obstacles, quest navigation and tutorials | [Maps and guides](maps/README.md) | Client and API |
| Source scene, historical labels, stable references and mission scripts | [Source scene](scene/README.md) | Asset preparer and release verifier |
| Home water, fixed obstacles and crystal fields | [Home terrain](maps/README.md#home-terrain) | Asset preparer and release verifier |
| Unit models, palettes, portraits, firing frames and fonts | [Visual bindings](assets/README.md) | Asset preparer, game and web build |
| Nickname length limits and bot names | [Identity](identity/README.md) | Web and API for length limits, API only for bot names |
| Public Telegram bot and community names | [Telegram destinations](identity/README.md#telegram-destinations) | Game, web, API and operator tools |
| Bot and raid policy | [Server rules](balance/server/) | API |
| Signed launches and reserved gifts | [Events](events/README.md) | API |
| Seasonal map appearance | [Public events](events/public/README.md) | Web shell |
| UI, dialogue, notifications and errors | [Languages](locales/README.md) | Separate game, web and server compilers |

Use English keys and comments, UTF-8, the `.yml` extension, `---` on the first line and two spaces per indentation level. Keep nonempty maps and sequences in block style. Use `{}` and `[]` for empty collections. Quote translated text, timestamps and strings containing punctuation with double quotes. The standard library compiler supports the [documented subset](balance/README.md). Never store credentials, player records or private import files in this directory.

## Which files should I edit?

| Purpose | How to use the files |
| --- | --- |
| Current settings | Edit the live catalogs in `balance/shared`, `balance/server`, `maps`, `identity`, `events` and `locales`. Follow the guide for the affected domain. |
| Existing purchases and battles | Keep [balance history](balance/HISTORY.md) immutable. Current orders also refer to the archive. A new tariff can require a new entry alongside the previous one. |
| Original scene | Keep [snapshots and historical labels](scene/README.md) for reconstruction and save compatibility. Edit current text in `locales`. Use `balance` for current prices. |
| Art imports | Use [visual bindings](assets/README.md) for layout and playback. The importer may reuse a track from the original scene or PC library. [Timeline selection](assets/timelines/README.md#which-rate-controls-playback) explains the precedence. `assets/legacy_scene.yml` also supplies building footprints used for placement. |
| Release checks | Balance and event manifests identify reviewed data independently of the application version. Locale placeholder definitions check the arguments used to format messages. Keep the migration registry even when it has no pending changes. |

## Checks

Run from the repository root. The following checks need Python 3 and the checkout only.

```sh
python3 -B tools/balance/compile.py --check-release
python3 -B tools/balance/events.py --check-release
python3 -B tools/maps/home.py
python3 -B tools/maps/guides.py
python3 -B -m unittest discover -s tools/maps
python3 -B tools/assets/bindings.py
python3 -B -m unittest discover -s tools/identity
python3 -B tools/locales/catalog.py
python3 -B tools/locales/telegram.py
python3 -B tools/locales/api.py
python3 -B -m unittest discover -s tools/locales
```

[The full development checks](../README.md#development) include the browser, balance and event tests. A full client build still needs fonts and artwork. Rebuild the client and API together for a shared rules or saved-state change. Run the archived order checks before editing a paid price.

## Import boundary

Treat a new source delivery as a candidate. Keep the unmodified files and their checksums in an isolated local directory. Record source version, language, identifiers, units and licenses. Convert source tables into the same named domains through a dedicated importer. Compare the candidate with the current resolved catalog, local edits and archived terms. Never replace the reviewed files automatically. Keep stable numeric IDs or provide a reviewed mapping and a save migration.

The [asset preparer](../tools/build/prepare.py) reconstructs the original scene using [frozen source strings](scene/README.md#compatibility-data). The scene digest identifies saves. The game installs editable text and balance after reading this base. Run the [vocabulary audit](locales/README.md) against each candidate scene. Check missing graphics, animation anchors, layout bounds and font coverage in a separate pack. Rehearse profile loading and active orders on a restored database before promoting a new scene.

## Where a change belongs

| Change | Location | Review |
| --- | --- | --- |
| A number, reference, restriction or reward that a designer can change independently | Named domain under `config/` | Validate types, units, bounds, references and saved orders. Keep one editable source per value. |
| Player-visible copy | [Language catalogs](locales/README.md) | Keep formatting arguments consistent. Use a stable protocol code for actions triggered by an error. |
| A formula, receipt check, AI decision, ownership check or state transition | Shared Rust library or server | Exercise the real implementation with old and new fixtures. Changing the evaluator may require versioning it. |
| The rules for an order that is already running | [Order history](balance/HISTORY.md) and server-written order fields | Keep published terms and validate against the original debit. |
| Player inventory, job progress, granted rewards and seeded objects | Saved state or server database | Preserve identities and perform an explicit migration when required. |
| Deployment addresses, credentials and model files | Deployment environment or reviewed local artifacts | Keep them out of public configuration and web exports. |

### Boundaries to keep under review

* The [building dictionary](balance/shared/buildings.yml) also supplies engine role IDs. Sale eligibility is checked at the time of sale. A paid site retains its cancellation policy. Historical deletion receipts, ownership and busy state remain engine checks.
* [Production aliases and legacy timing](../shared/src/base/balance/legacy.rs) connect old receipts and artwork to the present vocabulary. Published [terms](balance/HISTORY.md) preserve paid orders, sales, land purchases, repairs and mission payouts. Changes to evaluator code, object identities or campaign geometry still need a separate compatibility review.
* [Home placement](maps/README.md) applies to new profiles. The preparer bakes [water and fixed positions](maps/README.md#home-terrain) into the shared scene. The [source assembler](scene/README.md) resolves identities, footprints, campaign maps and triggers from configuration. The [asset catalog](assets/README.md) stores reviewed layout, atlas and timeline metadata. Original media and PC libraries stay external. Every imported gameplay row bound to a balance table needs a configured ID. The compiler and browser also use a small [build-only directory](assets/README.md#import-and-reuse). [HUD exports](../tools/build/ui.rs), [web assets](../tools/build/build.py) and [Flash imports](../tools/build/flash.py) retain their own paths. An import of another original client needs a reviewed source mapping.
* The [nickname catalog](identity/README.md#nicknames) supplies limits and bot vocabulary. Bot layouts, collision handling and assignment stay in the generator. [Telegram destinations](identity/README.md#telegram-destinations) contain public names only. Login routing and signed actions remain in code.
* The browser recognizes a rejected turn by HTTP 400 and the code `insufficient_energy`. It refreshes the snapshot once and never resends that rejected turn. Localized messages only control the displayed text. Cover each new recovery code with translated and untyped responses in [the bridge tests](../web/tests/pvp.test.mjs).

### Shared release compatibility

The browser release file carries three independent fingerprints. They are read from the compiled WebAssembly so a shell-only update keeps the identity of the installed runtime.

| Field in `version.json` | Inputs | Check |
| --- | --- | --- |
| `balance` | Resolved shared tables and parameters | Compare with the library linked into the API. |
| `contract` | Compiled home layout, quest guides, both tutorials, runtime catalog, historical settlement terms and a gameplay revision | Compare with the library linked into the API. |
| `scene` | SHA-256 of the prepared `scene.json` bytes | Compare with the bytes loaded by the browser and the API. This is also the save seed. |

For a new shared data source, add its generated output to [SHARED_OUTPUTS](../tools/build/compatibility.py) and its input paths to [Cargo tracking](../tools/build/config.rs). Increment `GAMEPLAY_REVISION` for incompatible Rust behavior or save semantics that do not change the data. A match does not establish that a database migration is safe. Run the migration preview separately.

Check the candidate against the preceding catalog using `python3 -B tools/build/release.py --previous "$previous/config/balance"`. This compiles the shared inputs in a temporary directory, checks event approvals and validates saved quest slots, legacy price lists and historical terms. Add the build paths for [artifact checks](../docs/pvp.md#preflight-and-recovery).

Translations, independent art files and server-only rules have their own release checks. Keep the web bundle, API binary, pack and manifest together when rolling back. See [release instructions](../docs/pvp.md#releases).
