# Source scene and saved games

The game uses the digest of the prepared `scene.json` in saved profiles. Replacing an old label inside that file can change the digest, even when the game later replaces the label with a translation. The [assembler](../../tools/maps/blueprint.py) reconstructs the original field order before applying home terrain and artwork.

| Editing task | Source |
| --- | --- |
| Change a visible label, dialogue or translation | [Locales](../locales/README.md) |
| Change live campaign costs, rewards or prerequisites | [Mission rules](../balance/shared/missions.yml) |
| Bind an engine key to a named entry | [Stable identifiers](../balance/shared/ids.yml) and the corresponding domain catalog |
| Edit game cells, footprints, scripted events or objectives | [Maps](../maps/README.md) |
| Map original rank sprites and PC layers | [Art bindings](../assets/README.md) |

## Compatibility data

* [English](legacy/en.yml), [Russian](legacy/ru.yml) and [Chinese](legacy/zh.yml) preserve source strings used in historical scenes, including names and descriptions. [Campaign metadata](legacy/campaign.yml) preserves the old mission headers. These files have no translation fallback role.
* [Source identity](legacy/source.yml) pins the checksums of the two previous templates and the first resolved scene. The preparer accepts that older pack only when the resolved source still matches. Leave this record unchanged when editing a map.
* [template.yml](template.yml) defines the assembly order. The loader joins the named [snapshot fragments](snapshot/) into the root object and its nested combat object. Each JSON file groups historical fields by purpose. Retain the order of the fields within a file. The loader checks for missing, additional and overlapping parts.
* [shared.json](snapshot/shared.json) is a pool of values referenced multiple times in the original graph. A `$shared` number indexes this pool. It is local to this snapshot and has no gameplay meaning. The assembler rejects invalid references, cycles and unused entries. Keep these records as generated data. Change the named map, balance, localization or artwork input for a gameplay edit.
* The previous `tools/build/layout.json` is retired. Old build markers still contain its checksum. Reuse requires the exact matching scene and verified import settings. A new import uses the template and resolved scene fingerprints.

The application archive supplies images, fonts and audio. The [mobile animation timelines](../assets/timelines/README.md) and [UI layouts](../assets/layouts/README.md) are versioned separately from this snapshot. Prepared builds reuse verified local assets. Keep the archive and extracted binary files outside Git.

## Checking a change

Run from the repository root without an IPA or cache.

```sh
python3 -B tools/maps/blueprint.py
python3 -B -m unittest discover -s tools/maps
```

The first digest covers the resolved source before terrain and art. The final save identity comes from the prepared pack. Compare both prepared scenes and follow the [upgrade procedure](../maps/README.md#versioned-home-upgrades) before releasing a change to that identity. Preserve published IDs, object UIDs and the order of trigger actions.
