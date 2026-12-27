# Localized text

Edit player-facing text here. The [historical scene strings](../scene/README.md) preserve save compatibility and stay fixed when translations change.

Use the same relative file and English key in each language folder. The saved language identifiers remain 0 for English, 1 for Russian and 2 for Chinese. The menu exposes English and Russian. Imported Chinese profiles use English for missing scene entries. The web bridge retains its existing English/Russian switch.

| Source | Content | Build |
| --- | --- | --- |
| [units](en/game/units.yml), [buildings](en/game/buildings.yml), [quests](en/game/quests.yml) and the other scene domains | Original client vocabulary, corrections and additional objects | [Game compiler](../../tools/locales/catalog.py) |
| [game/native.yml](en/game/native.yml) | Game messages and Rust format strings | Client and shared rules library |
| [web.yml](en/web.yml) | Loading, errors, dialogs, settings and installation | [Web compiler](../../tools/build/web_locales.py) |
| [telegram.yml](en/telegram.yml) | Bot messages and buttons | [Telegram compiler](../../tools/locales/telegram.py) |
| [api.yml](ru/api.yml) | Server response text in the original response languages | [API compiler](../../tools/locales/api.py) |

## Editing

* Put game vocabulary in the language's `game/` folder. Keep `web.yml`, `telegram.yml` and `api.yml` next to that folder. Cargo tracks each game folder recursively. Editing the browser shell can then skip Rust compilation, and changes to bot or API copy rebuild only the server.
* To rename the ST-105, edit `st_105_tank.name` in [Russian](ru/game/units.yml) or [English](en/game/units.yml). The [binding registry](bindings.yml) maps the named field to the original lookup key. Its spelling and case are part of the asset contract.
* Keep the original numbered arguments such as `[1]` and choice patterns such as `[1|# coin|# coins]`. Original languages sometimes use different arguments. [placeholders.yml](placeholders.yml) records those contracts per language. Update it only when the caller changes.
* For native copy keep named arguments such as `{price}`, positional fields and format specifiers. Use `\\n` for a line break. The shared build checks the English and Russian keys. Rust checks the actual formatting arguments. Chinese is partial for legacy content. Keep singular, few and many forms together for Russian.
* Web UI strings are escaped when rendering the default page. Keep placeholder names identical across languages. Use plain text. Include prices and counts as arguments where the game calculates them.
* Keep command identifiers, asset IDs, callback tokens and saved identifiers stable. API errors without a language context keep their original response language. Direct Telegram messages use the available Telegram locale. Queued notifications without a recipient locale default to Russian.
* Test long labels in both orientations. Inspect the shop, quest dialogs, gift, deployment and confirmation prompts. Check Russian quantities 1, 2, 5, 11 and 21 and English quantities 1 and 2.

## Validation

Run these commands from the repository root.

```sh
python3 -B tools/locales/catalog.py
python3 -B -m unittest discover -s tools/locales
python3 -B -m unittest discover -s tools/build -p 'test_web_locales.py'
npm --prefix web test
```

The game text digest is separate from the gameplay hash. Cargo compiles the catalogs into the output directory. Updating game text requires rebuilding the affected packages. Browser assets have their own content version. Server-only strings stay out of the web bundle.

## Checking a new source

```sh
python3 -B tools/locales/audit.py assets/pack/scene.json
```

The report lists unregistered keys in the supplied scene, deliberate overrides by language and unbound text fields. Unknown keys and unresolved visible text cause a nonzero exit. The audit classifies empty hints, removed quest markers and resource pack labels separately. The latter display the amount from the current product. The audit is read-only and accepts any candidate scene in the same format. For a different upstream format, add an adapter first. Keep the original pack unchanged while comparing candidate content.
