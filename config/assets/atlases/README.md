# Sprite atlas regions

The [ambient](../../../tools/build/animations.py) and [battle](../../../tools/build/battle_art.py) exporters share these tables. Buildings use [buildings.json](buildings.json). Unit poses use [idle](units_idle.json), [run](units_run.json), [attack](units_attack.json) and [death](units_death.json). The original PNGs remain external. The [animation timelines](../timelines/README.md) reference these tables by path and sprite ID. Only the explicit catalog import reads atlas XML.

Each atlas has a path relative to `Payload/warzone.app/data/game/`, without a file extension. The size is the PNG width and height in pixels. Each line in `regions` holds a sprite ID, x, y, width, height, frameX and frameY. IDs may have gaps. The exporter looks up the numeric part of the image filename and subtracts the two signed frame offsets from the pivot. These IDs do not specify playback order, timing or the number of animation frames.

The PNG digest binds the table to the source texture. The XML digest preserves the original `ambient.json` source record. A unit with a single source palette also records the digest of the XML after renaming its image path to the opposite side. The optional palette handoff checks this digest, the recoloured PNG and the renamed animation graph. Both palettes share the same coordinates.

## Verification

Run these checks from the repository root. They require only Python and the checked-in tables.

```sh
python3 -B tools/build/atlas_regions.py
python3 -B -m unittest discover -s tools/build -p test_atlas_regions.py
```

The fingerprint covers the exact bytes of all five groups. Prepared pack reuse compares it with the recorded input. The first extraction also supports older packs with a verified matching source. A changed table requires a fresh art export. Check the resulting clips and thumbnails before publishing.

## Importing another source

Use the reviewed asset manifest for that archive and a new output directory. The importer checks the archive digest, PNG bindings, sprite bounds, names, rotation flags and duplicate IDs. It refuses to overwrite an existing directory.

```sh
python3 -B tools/build/atlas_regions.py \
  --import-ipa warzone.ipa \
  --manifest tools/build/assets.json \
  --out .local/atlas-review
diff -ru --exclude=README.md config/assets/atlases .local/atlas-review
```

The importer selects the four unit poses and the idle or working building textures present in the asset manifest. Review changes in paths, dimensions, hashes and sprite IDs together. Preserve one row per sprite. An unfamiliar archive layout or rotated sprite needs a corresponding exporter change before adoption.
