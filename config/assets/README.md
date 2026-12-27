# Visual bindings

[Battle](battle.yml) and [fonts](fonts.yml) are reviewed links between the game and the original art. The build reads these files with the same block YAML reader as balance. The client never parses YAML. Keep source images, archives and extracted fonts in the local asset directories.

## Editing

* Resolve portrait names through [combat](../balance/shared/combat.yml) and building names through [buildings](../balance/shared/buildings.yml). The supported portraits follow the client's reward unit list. Match each model to the original scene. The optional palette manifest must still supply all four poses for each extra palette and pass checksum validation. Without the manifest the importer uses the original atlases.
* Use compass directions such as `se` and `sw`. A squad uses a 224 px square. Layers are drawn in file order. Each position is the top left of a sprite scaled to the specified height. The ability icon is a square crop of the black idle atlas.
* Set `frames_before_flash` to the number of completed frames before a shot. Zero fires immediately. A model prefix covers every upgrade. Buildings use their own IDs. Unlisted actors fire immediately.
* The selected attack track supplies FPS for the current direction and palette. Three completed frames at 8 FPS give 375 ms. At 16 FPS they give 187.5 ms. Increasing FPS alone does not add in-between frames. See [which rate controls playback](timelines/README.md#which-rate-controls-playback) before editing a timeline.
* The count must be smaller than the length of every matching clip. For layered clips the longest frame sequence controls the shot, so a one-frame shadow does not hide a cannon's recoil. The build checks model prefixes and timings against the scene blueprint. The client also checks actual clips, including imported Flash and supplemental layers, when loading the pack. Timing-only edits require a client rebuild and reuse the artwork.
* The importer applies `unit_offset_y` to ambient and supplemental unit graphs and `run_speed` to supplemental run clips. Movement playback uses `tiles_per_second` multiplied by `run_speed`. Tracks already baked into the original scene retain their source timing. Check both kinds of units before changing movement speed.
* Change font filenames using case-sensitive names from the original app bundle root. Run the preparer once when selecting a new file. Keep the role keys stable. The native and WebAssembly clients embed shared and client faces for measuring text. The web shell copies shared and web faces under the CSS names, e.g. `candara_bold` becomes `candara-bold.ttf`.

## Checks

From the repository root, validate the files and compare their bindings against the tracked scene blueprint. These checks require only Python.

```sh
python3 -B tools/assets/bindings.py
python3 -B -m unittest discover -s tools/build -p test_asset_bindings.py
python3 -B -m unittest discover -s tools/build -p test_scene_bindings.py
python3 -B -m unittest discover -s tools/build -p test_ui_layouts.py
python3 -B -m unittest discover -s tools/build -p test_atlas_regions.py
python3 -B -m unittest discover -s tools/build -p test_animations.py
```

With local art installed, run `python3 -B tools/build/prepare.py` and rebuild the client. The preparer records the resolved import settings in `build.json` under `inputs["battle.yml"]`. Use a fresh web build for font changes.

## Import and reuse

A full import reads the verified IPA, selected PC cache files and [source scene](../scene/README.md). Local media supply images, fonts, audio and the PC sprite libraries. The [animation timelines](timelines/README.md) and [UI layouts](layouts/README.md) used by the mobile art exporters live here. Normal builds read the reviewed descriptions directly. No original executable or SWF code runs in the game.

[rank_icons.yml](rank_icons.yml) binds 19 title slots and five grade slots to the original rank atlas. Preserve the case and spelling of each symbol. Titles use the whole symbol and grades use its `bkg` child. The file controls the artwork only. Reimport after a change. The preparer records its fingerprint in `build.json` under `inputs["rank_icons.yml"]`.

[legacy_scene.yml](legacy_scene.yml) preserves the historical PC overlay for the fence, medicine crates, cannon, hospital and Foreign Ministry. Its original labels, costs and field order reproduce the scene bytes used to identify existing saves. The importer checks this frozen snapshot and records its fingerprint under `flash["legacy_scene.yml"]`. Edit live prices, rewards and attributes in [shared balance](../balance/README.md). Packs created before these two fingerprints are accepted only with the original bindings.

[Atlas tables](atlases/README.md) identify each region of the unit and building PNGs by name, rectangle and frame offset. A fresh export checks the source image size and checksum. Only the explicit catalog import for a new handoff reads the corresponding XML.

[Backgrounds](backgrounds.yml) stores source rectangles, pivots, destination rectangles and the PC tutorial decoration positions. The tutorial uses 194 shared anchors and four PC flowers. Preserve the 27 additional mobile positions in the source snapshot. The [PC map projection](../../pc-cache.toml) locates the origin and half-tile axes on the stitched SWF image. The alignment check uses the historical water mask in [world.json](../scene/snapshot/world.json). Changes to the playable shore go in [water.yml](../maps/water.yml) and require a map migration.

The PC checksum table retains four historical entries for compatibility with existing packs. The collector and importer both ignore `decor.xml`, `buildings.xml`, `defaultmap.json` and `tutorial_mission.json`. The rank and fence importers also work without the IPA game configuration XML.

| Directory | Contents | Used by |
| --- | --- | --- |
| `assets/pack/` | Scene, art, sound and verified metadata | Native game, web packaging and API |
| `assets/pack-inputs/` | Selected fonts, quest icons, web shell graphics, original compressed audio and local checksum index | Compiler and browser build only |
| `assets/ok-hud/` | Separately exported PC interface layers | Client compiler for the PC interface |
| `assets/.pack-ipa/`, `assets/flash-cache/` | Intermediate scene and extraction cache | Full imports only |

When updating an existing PC HUD export, keep the original camouflage and top trim in `deployment/scout.png`. The round resource background in `deployment/well.png` is shape 1 from the PC battle HUD, exported at 160 × 160 for a 40 × 40 layout slot. To prepare it once, set `HUD_SWF` to the path of `bc_gui_005_battle_hud_v4.swf` and run the following from the repository root.

```sh
out=$(mktemp -d)
ffdec -format shape:svg -zoom 4 -selectid 1 -export shape "$out" "$HUD_SWF"
inkscape "$out/1.svg" --export-type=png --export-filename=assets/ok-hud/deployment/well.png
```

Distribute the PNG with the other local PC HUD layers. Regular builds do not need the SVG or the export tools.

Run `python3 -B tools/build/prepare.py` once with the original files after upgrading from an earlier pack or changing baked settings. A custom `--output` creates its inputs beside that directory with the suffix `-inputs`. Keep both directories together when moving a build. A full import reads selected files directly from the archive and leaves existing local research extractions untouched.

Repeat imports prepare changed artwork and the companion input index on the same filesystem as the output. Both must verify before the first directory switch. Run a single importer with no concurrent build readers. A failed switch restores the previous directories. If recovery is interrupted, preserve any `.pack.previous` and `.pack-inputs.previous` siblings, restore the matching pair and run the prepared checks before retrying. Use a separate output directory for map changes.

Run `python3 -B tools/build/build.py --web --prepared` for subsequent builds. This uses the prepared inputs and the same PC HUD export and branding as the original build. The source IPA, its extracted directory, raw SWFs and intermediate scene are unnecessary. Before Cargo runs, the builder checks the source manifest, blueprint, import settings, PC mapping for a composite scene, scene and sidecar hashes, registered textures, fonts, sounds and the [configured home terrain](../maps/README.md#home-terrain). It verifies all selected build inputs. If these checks fail, restore a matching pack or repeat the import. Deploy the finished web distribution and matching runtime pack. Keep compiler inputs local. The downloadable `warzone-cache.wzcache` is a browser bundle of the compiled game produced by [web_cache.py](../../tools/build/web_cache.py). It is separate from the PC source cache.

The web build skips obsolete PNG exports that a previous import left on disk. A PNG referenced by a current catalog or listed in the source manifest stays eligible for packaging. The Flash overlay can also replace a registered IPA texture. The browser excludes the original once only its registration remains. The preparer keeps both local packs intact.

To verify both prepared directories without invoking Cargo, run `python3 -B tools/check.py --scripts-only --prepared` with the development dependencies installed. Source-only tests can skip missing original art.

Changes to portraits, the ability icon, `unit_offset_y` or `run_speed` require a new import. Muzzle timing and `tiles_per_second` only require a client rebuild. Run a full import after changing palettes, original art or importer code. The prepared check cannot inspect an absent source archive.

The original scene identifies saves. Keep the [assembly order](../scene/template.yml), [source checksums](../../tools/build/assets.json) and [Flash export table](../../pc-cache.toml) separate from these bindings. Evaluate any new source delivery in a separate pack and compare file hashes before promotion.

## Reviewing a new media delivery

1. Keep the delivery and its checksums in private storage. Use a separate working tree and an empty output directory. Record the current scene digest and retain the current pack, web build and API together.
2. Compare the [atlas regions](atlases/README.md#importing-another-source), [timelines](timelines/README.md#reviewing-another-archive), [selected layout nodes](layouts/README.md), background positions and PC library digests. Review changes in symbol names, pivot coordinates, frame order and palette mappings before replacing tracked metadata. Keep new images, fonts, sound and source archives outside Git.
3. Build the candidate with a fresh import. Compare registered file paths and digests against the current pack. An unchanged delivery must reproduce the same runtime files. For changed content, explain every difference and check whether existing saves need migration.
4. Repeat preparation with the verified cache. Build the API and browser client, run the [native checks](../../AGENTS.md) and inspect loading screens, HUD markers, building directions and combat on phone and desktop. Follow the [release checks](../../docs/pvp.md#releases) on a restored database before publication.
