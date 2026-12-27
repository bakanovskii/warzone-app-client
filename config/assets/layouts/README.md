# UI layouts

The [layout importer](../../../tools/build/import_timelines.py) keeps only the nodes used by the game and the loading screen. These files contain geometry, style and references to local artwork. Preserve the YAML document marker, block collections, original key casing and drawing order. The shared [validator](../../../tools/assets/ui_layouts.py) checks sizes, roles and references before export.

| File | Contents | Rebuild after edits |
| --- | --- | --- |
| [mission_markers.yml](mission_markers.yml) | Two resume markers, each with a button and progress text | Art import |
| [map_hints.yml](map_hints.yml) | Four training hints, the battle marker and the ready item placeholder | Art import |
| [rank_icons.yml](rank_icons.yml) | The title layers and grade backgrounds referenced by the [slot bindings](../rank_icons.yml) | Art import |
| [loading.yml](loading.yml) | Logical coordinates for the long, phone and iPad loading screens | Web build |

Mission nodes inherit parent positions. Each image adds its own pivot. The responsive HUD places the root markers. The item hint reserves `imageFrame` for its dynamic image. Training hints use cropped exercise icons, with additional units sharing the basic hint layout. The preparer writes the resolved mission symbols to `mission_ui.json` and their configuration fingerprint to `build.json` under `inputs.mission_ui`.

The loading layout already includes accumulated parent positions and each element’s pivot. The web builder writes `loading-layout.css` directly from these coordinates. A prepared web build needs the local image files. Older companion directories may also contain `data/ui/progress/progressscreen.json`. Its checksum is verified until a successful reimport retires it. The CSS uses the tracked layout in either case.

Use the [review import](../timelines/README.md#reviewing-another-archive) to compare a new delivery against these files without modifying the installed pack.
