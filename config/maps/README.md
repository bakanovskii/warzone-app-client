# Maps and guides

[home.yml](home.yml) defines the opening camera and start positions of the headquarters, tent and four troopers. The browser and API use the same compiled layout. Two troopers start deployed, so the file also contains their return cells.

## Campaign and geometry

[Geometry](geometry.yml) defines the padded grid, isometric projection, initial fog and object footprints. A footprint is the number of cells occupied on the ground. Sprite sizes, shadows, pivots and click shapes use separate presentation data.

[Land](../balance/shared/land.yml) owns plot IDs. The source scene uses all `ids.plots` in numeric order for a stable save identity. Change `available` to control which plots the game exposes and `plots` to price purchases. A plot can exist without a purchase price. Changing the ID registry itself requires a scene compatibility review.

Each [mission](missions/) defines its factions, placement, obstacles, zones, terrain and ordered triggers. Terrain runs start at the given cell and advance along the y axis for `length` cells. Preserve the order of events and actions. Use a type alias such as `trooper` for `mItemId`, or keep the `"{ANY}"` wildcard. Use `text_key` for named [dialogue bindings](../locales/bindings.yml). The engine implements each action. Supporting a new action requires a corresponding engine change and an update to the [assembler](../../tools/maps/blueprint.py).

Keep the published mission key in [ids.yml](../balance/shared/ids.yml) and the alias in [mission rules](../balance/shared/missions.yml). A prepared pack must match the configured projection, dimensions and campaign data. Check the [source scene](../scene/README.md) before preparing an updated pack.

### Movement blockers

`locked` marks cells that block movement even when no object occupies them. Use `locked: []` when a mission has no such cells. The [military factories](missions/military_factories.yml) and [zombie mission](missions/zombie_mission_1.yml) use rectangles with inclusive endpoints, like [water.yml](water.yml).

```yml
locked:
  - x_from: 5
    x_to: 7
    y_from: 8
    y_to: 11
```

This rectangle covers 12 cells in columns 5 through 7. Enter whole map coordinates inside the mission bounds. Columns start at zero. Keep the 16-cell archive padding in `fog` and `terrain` only. The compiler rejects overlapping rectangles, merges adjacent intervals and preserves empty columns. The [battle engine](../../shared/src/battle/mod.rs) reads each column as pairs of y coordinates with an exclusive upper bound. It adds the padding and marks only free cells, so keep authored locks even where they coincide with water or objects.

## Editing the layout

1. Edit `x`, `y` or `facing` for the named object. Use map cells from −16 through 111 and one of `se`, `sw`, `ne`, `nw`. Check the full footprint against land, ownership, neighbours and available artwork. The camera uses projected world coordinates and zoom from 0.12 through 2.
2. Keep the archive `uid` and `type` attached to the same object. Type aliases come from [buildings](../balance/shared/buildings.yml) and [units](../balance/shared/combat.yml). The compiler checks field names, aliases, coordinates, repeated UIDs and repeated centres.
3. Run the checks below. The Python checks work without the asset pack. The native tests also load the prepared scene, check the bindings and create a fresh profile using the game's placement validator.

```sh
python3 -B tools/maps/home.py
python3 -B tools/maps/guides.py
python3 -B -m unittest discover -s tools/maps
cargo test --locked --workspace --lib base::home::tests
cargo test --locked --workspace --lib stacked_obstacles_require_only_one_clear
```

Rebuild the client and API together. Only new profiles receive the starting positions and camera. Loading a save preserves player moves, deployed units, cleared objects and the saved camera. Changes leave the prepared scene and its save checksum intact.

## Quest navigation

[quest_navigation.yml](quest_navigation.yml) sets the guide defaults and exceptions. Use quest names and exercise kinds from [quests.yml](../balance/shared/quests.yml). An override must identify exactly one exercise in that quest. The compiler follows the order of its exercises and keeps empty lists for retired quest IDs.

- `button` enables the guide button on an unfinished objective.
- `quick` controls the shortcut for routes to buildings. Other route types ignore this flag.

## Battle tutorials

[tutorial.yml](tutorial.yml) describes the opening mission. [pvp_tutorial.yml](pvp_tutorial.yml) describes the introductory deployment against the NPC base. The build compiles both and the quest links into `guides.json` in Cargo's output directory. Both the API and the game install this data after loading the scene. The compiler only needs files under `config/`.

For wording changes, edit the corresponding entries in `dialogs.yml`, `social.yml` or `common.yml` in each [language's game folder](../locales/README.md). The guide files reference [bindings](../locales/bindings.yml) such as `dialogs.dialog_tutorial0`. The client uses the resulting key to pick the speaker and look up the translated text at display time.

- In the opening mission, `hole` highlights a target and `arrow` draws a pointer. Check presentation changes on desktop and mobile. The presence of `button` switches input from a mission action to confirmation. The last step waits for the exit control.
- The PvP camera follows named zones in `pvptutorial_1`. The flags `animate` and `show_placement` preserve the original dialogue directives. The current game advances to placement when it reaches the end of the sequence.

Saved battles refer to steps by index and may contain a selected unit, pending route or camera movement. Keep the order, IDs, confirmation steps, targets, zones and camera durations stable. Changing these requires a migration for active tutorials and a review of the battle input handlers. The Python tests check these fields against the tracked layout. Scene loading also checks enemy UIDs and camera zones.

## Home terrain

[water.yml](water.yml) contains rectangles of water. Both endpoints are included. Use unpadded game coordinates from −16 through 111. Unlisted cells are dry. The compiler indexes the mask by **x first**, then y, and adds 16 on each axis. For example, (22, 67) is water and (67, 22) is land. The mask controls placement and combat. Shoreline artwork comes from the original terrain tiles and needs a separate visual check after any change.

[fixed.yml](fixed.yml) assigns a centre cell to each crystal field and obstacle. Use building aliases from [buildings.yml](../balance/shared/buildings.yml) and obstacle groups from [land.yml](../balance/shared/land.yml). Keep each UID attached to its original type. The current crystals occupy 5 by 5 cells and each obstacle occupies one cell. The preparer checks full footprints against water, map bounds, starting positions and other objects.

The [map compiler](../../tools/maps/home_map.py) writes both game and padded archive positions while importing a fresh pack. The tracked template retains artwork references, object order and the reference positions used by regression tests. Those positions are overwritten during import. The browser and API read the same prepared scene. Editing these two files requires a new pack. Cargo alone cannot update them. Pack reuse and release verification both compare the actual scene against the configured geometry.

## Archive compatibility

Water and fixed positions affect existing profiles, raids and clearing receipts. Even a one-cell move can change the scene digest. Build a separate candidate, compare it and prepare a versioned migration before publishing a changed map. Keep the current pack and the reference regression test intact while reviewing a proposal. A change to the opening camera or a movable starter belongs in [home.yml](home.yml) and preserves the scene digest.

`stacked_obstacles` resolves overlapping clearable objects for both new and existing profiles. Each pair identifies the two archived UIDs at one cell. The game exposes the visible object and keeps both records. A receipt for either object frees the cell. Scene loading rejects missing pairs, unmatched UIDs and additional overlaps. Review these pairs when importing a new source map.

### Comparing a future import

Keep the published pack in place. Pass the original and the proposed pack directories or their `scene.json` files to the local comparison tool, in that order. It reads only those files and writes the report to standard output.

```sh
python3 -B tools/build/prepare.py --output /path/to/candidate/pack
python3 -B tools/maps/compare_scenes.py assets/pack /path/to/candidate/pack
python3 -B tools/maps/compare_scenes.py assets/pack /path/to/candidate/pack --json --limit 12
```

The report counts added, removed and changed records by section. `--limit` controls the number of examples in each group. A changed example shows the first differing field. Cell keys use map coordinates `x,y` with the archive padding of 16 cells removed.

| Scope | Checks |
| --- | --- |
| Home | Object UIDs, archived state and positions, type, footprint, declared Flash rotations, water, projection, visible bounds, expansion bounds and starting plots |
| Battles | Combat type footprints, mission names and IDs, factions, ordered entities and obstacles, zone geometry, fog, water tiles and blocked runs |
| Scripts | Trigger order and content, objective actions and references to zones, object types and scene UIDs, including declared spawns |

Exit code `0` means the raw scene digest and compared fields match. Code `1` calls for a migration review. Even an artwork-only change to the scene can change its SHA-256 and affect saved profiles. Code `2` signals an unreadable input, invalid structure or broken reference. Resolve those errors before comparing again.

The report covers the static inputs to movement. It does not simulate routes, test active battles, apply configuration overrides, inspect artwork or authorize a new save identity. Verify the candidate with the current configuration, native tests and representative saved profiles before replacing the published pack.

The [release verifier](../../docs/pvp.md#preflight-and-recovery) saves digests of map sections and catalog entries in private deployment state. New types and independent missions can be added while keeping previous definitions and maps intact. It also checks the compiled tutorial steps, so moving a target in a guide can require a migration even when `scene.json` stays unchanged. Wording and arrow changes leave these targets intact. A replacement scene must explicitly support the previous seed. Investigate changed sections with the comparison above and provide a migration for affected saves before replacing the baseline.

### Versioned home upgrades

Keep [migrations.yml](migrations.yml) empty for the current layout. A version 1 entry describes the direct transition from one published scene to the target in [fixed.yml](fixed.yml) and [water.yml](water.yml). Use the SHA-256 of the original `scene.json` as `from_scene`. Enter unpadded map coordinates. The following example illustrates the format for one obstacle and one water cell.

```yml
---
schema: 1
migrations:
  coast:
    from_scene: "<64 lowercase hexadecimal digits>"
    obstacles:
      - uid: "<existing single-cell obstacle UID>"
        from_x: 8
        from_y: 11
        to_x: 9
        to_y: 11
    terrain:
      - x: 8
        y: 11
        becomes: water
```

Use `becomes: land` to remove water. Leave an unused list as `[]`. Every supported source needs its own complete entry. The compiler checks the target positions. The release verifier reverses the declared edits in memory and compares the result with the deployed fingerprints. It rejects any unrelated changes to existing geometry or scripts. Keep object identities, stacked pairs, crystal fields, mission triggers and guide targets unchanged. Such changes require a separate migration design.

Run the [pack preview](../../docs/pvp.md#preflight-and-recovery) with the original pack and a restored database. A live raid, a pending clear on a moved obstacle or an occupied destination stops the upgrade. Cleared obstacles stay cleared. The server migrates players and bots in a single transaction, increments profile revisions and invalidates prior command replies and defence projections. Native saves use the same geometry checks. Keep the prior artifacts until the updated clients and profiles have passed verification.

#### Updating artwork after a terrain change

Suppose release B moved a palm and changed the shoreline from release A. Release C updates only artwork or metadata. Keep the complete A migration under `migrations` so offline players can upgrade directly from A to C. Add a sibling entry for B. Run `python3 -B tools/maps/compare_scenes.py /path/to/B /path/to/B --json` and copy both values from `base`.

```yml
---
schema: 1
migrations:
  # Retain the coast entry from A here.
  release_b:
    from_scene: "<sha256 of B>"
    unchanged_home: "<home_sha256 of B>"
```

`from_scene` identifies the exact source file. `unchanged_home` covers the water mask and every home object's UID, kind, type, direction, position and footprint. Keep both lowercase SHA-256 values quoted. The entry accepts no edit lists. An empty pair of edit lists remains invalid.

Prepare C in a new directory and compare B with C. Expect a different scene digest, identical `home_sha256` values and no map changes. Review A against C separately. The release verifier still checks saved missions, scripts and tutorial targets. The native reader checks the source seed and the target home fingerprint. The offline installer also recomputes the fingerprint from B before updating profile seeds. This path leaves the home geometry, raid snapshots and command revisions intact unless a separate balance correction changes a save.

When a later release changes home geometry, replace each affected `unchanged_home` entry with its own complete migration from that source. The build rejects stale home fingerprints, even for releases older than the current deployment.
