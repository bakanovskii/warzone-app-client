# Animation timelines

These five technical JSON tables describe the mobile clips used by the [ambient](../../../tools/build/animations.py) and [battle](../../../tools/build/battle_art.py) exporters. Each [atlas](../atlases/README.md) has one timeline entry in the same group. The first import retained 213 entries and 2,998 symbols. Images stay in the local archive. Static tracks in the [scene snapshot](../../scene/README.md) and PC artwork have separate sources.

## Which rate controls playback?

The [source snapshot](../../scene/README.md) contains already sampled tracks. Their numeric rates and frames contribute to the save identity. Treat those files as compatibility data. A second occurrence of a model in these tables describes the original mobile clip used by the art importer.

* The [battle exporter](../../../tools/build/battle_art.py) keeps an existing track for the same model, palette, direction and pose. It exports missing tracks and explicitly replaces approved palette variants and repaired shadow clips. Editing a mobile timeline alone leaves an existing battle track unchanged.
* For example, the yellow BMP facing southeast has a 15 FPS mobile run clip. Its existing battle track already contains the result of the original 1.5 multiplier, 22.5 FPS. The exporter applies `run_speed` once when creating a supplemental run track. The client also uses it with `tiles_per_second` for movement time.
* [Ambient playback](../../../shared/src/presentation/animation.rs) can bind a matching idle or working graph to an existing texture. PC replacements can supply a different track. Check the actual layer and palette in the prepared pack when reviewing a change.

## Reading the tables

Each symbol is one line with a playback rate in frames per second and an ordered array of frames. A frame holds a list of operations in drawing order. An empty list still advances the clock. Nested clips keep their own frame sequences. The importer resolves instance references in depth-first order, starting at index zero for the root.

| Record | Meaning |
| --- | --- |
| `["image", x, y, sprite]` | Draw the numeric sprite ID from this atlas |
| `["image", x, y, sprite, pivotX, pivotY]` | Apply an explicit pivot |
| `["clip", x, y, frames]` | Start a nested clip |
| `["change", x, y, index]` | Reuse an earlier image or completed nested clip at this position |

Coordinates use the original logical pixels. The compiler doubles them for the texture resolution and subtracts the atlas frame offsets from the pivot. The root stays at the origin. [Battle settings](../battle.yml) supply the unit anchor and running speed. Changing FPS changes the duration and may affect shot timing. If you edit frame order or insert nodes, recheck every later instance reference. Preserve exact symbol names including historical trailing spaces.

`source_sha256` preserves the digest of the original animation description for ambient source records. Single-palette units also retain `palette_sha256` for the approved handoff after renaming the original side. Keep these provenance fields unchanged when tuning playback. The compiler checks the handoff against the renamed XML and timeline digests and verifies the PNG against the atlas.

The prepared pack records a separate fingerprint over the five JSON files in `inputs.timelines`. A changed table requires a fresh art import. A pack from before this field existed can use only the verified original tables and [layouts](../layouts/README.md). Check frame counts, shots, shadows and thumbnails after a change.

## Reviewing another archive

Run the [atlas import](../atlases/README.md#importing-another-source) first for a new handoff. Use an empty destination path and the matching asset manifest. Omit `--atlases` to reuse the current atlas catalog. The command below uses the new catalog for comparison. Only this explicit tool reads the source animation and UI descriptions.

```sh
python3 -B tools/build/import_timelines.py \
  --ipa warzone.ipa \
  --manifest tools/build/assets.json \
  --atlases .local/atlas-review \
  --out .local/timeline-review
diff -ru --exclude=README.md config/assets/timelines .local/timeline-review/timelines
diff -ru --exclude=README.md config/assets/layouts .local/timeline-review/layouts
```

The importer checks the archive digest and each PNG binding, then compiles the result to validate symbol graphs and UI roles. Review the differences before replacing any tracked files. Run the [source checks](../README.md#checks) and compare the resulting art in a separate prepared directory.
