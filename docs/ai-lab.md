# Battle AI lab

[Prepare the assets](../README.md#play-locally) first. The desktop lab uses a disposable profile. The native arena runs the same engine headlessly. See [experiment results](ai-training-summary.md) for benchmarks.

## Tactical puzzles

```bash
python3 -B tools/build/run.py --ai-puzzle list
python3 -B tools/build/run.py --ai-puzzle range-corner --play-as defence
python3 -B tools/build/run.py --ai-puzzle-check advanced --puzzle-json
```

Select a unit and click its destination or target twice. Space skips a turn. F8 plays a model move. F9 plays a proven opening. The exam accepts a [puzzle ID](../training/tactical-puzzles.json), a difficulty or `all`. It scores opening choices and completed objectives separately.

Run each proof audit with a prepared pack. Set `PUZZLE_ID` to restrict the audit and `PUZZLE_NODES` to change the search budget.

```bash
cargo test --locked --lib audit_authored_tactics -- --ignored
cargo test --locked --lib audit_unrestricted_wins -- --ignored
```

The first checks authored goals. The second checks forced terminal wins for each side against all legal replies after any fixed opening. A search that runs out of time or reaches its horizon leaves longer play unresolved.

### Position editor

```bash
python3 -B tools/build/run.py --no-build --ai-puzzle-editor mirror-guard-north
python3 -B tools/build/run.py --no-build --puzzle-file .local/ai-lab/positions/mirror-guard-north.json
```

Drag units, edit stats and select an objective building. Save writes a copy under `.local/ai-lab/positions/`.

## Open-ended raid

```bash
python3 -B tools/build/run.py --no-build --ai-lab baseline
python3 -B tools/build/run.py --no-build --ai-lab training/matchups/policy.json \
  --ai-value training/matchups/value.json --ai-simulations 64 \
  --ai-scenario strongpoint --ai-mode raid
```

With weights supplied, the client prints the playtest log path. Logs stay in `.local/ai-lab/playtests/`.

## Arena and self-play

```bash
cargo build --release --locked --example ai_arena
mkdir -p .local/ai-arena
target/release/examples/ai_arena assets/pack 100 baseline .local/ai-arena/baseline
python3 -B tools/ai/run_self_play.py --out .local/ai-arena/self-play/first \
  --battles 1000 --jobs 3 --shard-size 100 --simulations 32
```

Reuse the output directory to resume and inspect `progress.json`. Train the [policy](../tools/ai/train_self_play_policy.py) and [value model](../tools/ai/train_self_play_value.py) on training families only. For two-sided star training, feed `raid`, `mission` and `position` as JSONL to `ai_arena --raid-star-self-play PACK VALUE POLICY SIMULATIONS PLY_LIMIT SEED`. Use [the star trainer](../tools/ai/train_raid_star_self_play.py) with `--separate-finish` and samples containing `finish_index` to distinguish Hold from Finish.

### PvP regression checks

Use `--raid-native-replay` to verify recorded commands and payouts. Add `--audit-search-coverage` to inspect explored replies. Use `--raid-defence-stress` for full matches against frozen attackers on identical deployments. Freeze the seed, budgets, arena, pack and checkpoints. Check command digests across hosts with [the CPU benchmark](../tools/ai/bench_raid_cpu.py).

A defence win means zero attacker stars at official settlement. Report wins, stars, honor, headquarters losses, unresolved games and p95 latency. Exclude repetitions and time limits from outcome labels. Pair results by start and opponent, then resample whole layout families for intervals.

### Paired defence training

[Policy pairs](../tools/ai/train_raid_policy_pairs.py) takes a JSON array with `family`, `split` (train or valid), `window`, `anchor` and `choices`. Each choice has features `x` and at least two matched `games` from the same decision and attacker. Supply 105 features for v10 (104 plus Finish) or 161 for the compact v1 plan. Each game encodes four values in order.

1. Reference stars minus alternative stars.
2. Reference three-star indicator minus alternative three-star indicator.
3. Alternative zero-star indicator minus reference zero-star indicator.
4. Reference attacker honor minus alternative honor, divided by 300 and clipped to [−1, 1].

[Reply routing](../tools/ai/train_raid_reply_router.py) takes two JSON arrays. Keep tournament families out of both.

- `--pressure` needs one row per family, style and phase with `family`, `style`, `phase` (fourth_reply, objective_approach or first_star), `source` (archive or generated), `split` and 119 pre-decision features in `x`. Include archived fourth replies from all five styles in each training fold.
- `--pairs` needs `family`, `style` and `stars` in base, first donor, second donor order. Use the same prefix through attacker command four. Encode unresolved outcomes as null.

### Training attackers and defenders together

Call [run_league](../tools/ai/run_raid_league.py) with a private arena adapter. Freeze the training and validation families, a separate panel per generation and a reserved final panel. Pin files, adapter code and model dependencies in `inputs`. Reuse the run directory to resume with unchanged hashes.

- For confirmation set `strict_protocol=True`. Supply `old_attack`, `mini_manifest` and `layouts` from `prepare_raid_population.layout(position)` for every scheduled and reserved family. Declare prior layouts to exclude duplicates and near matches.
- Compute `layout_digest`, `attack_sha256` and `defence_sha256` from actual inputs. Use `pair_parent_digest` for paired defenders. Include `start_digest(position, mission)` in each tournament cell and check against the frozen roster.
- For v4 set `defence_mode="pair"`, `replay=None` and `primary_metric="win"`. Match `reply_window` to the seed's `fit.json` and pin it with `value.json` via `match_parent`. Pin arena and opponent dependencies via `continuation`. Collect complete menus for both `old` and `new` in `adapter.pair_responses`, with aligned `stops` and `y`.
- Only executed changes consume a slot. Set `history_window.unlock_replies` to reserve later slots, `pair_phase_starts` to balance phases and `diverse_targets` to vary candidate targets. [Replay sequences](../tools/ai/collect_raid_sequence.py) using the prefix produced by the preceding move.

The [strict scorer](../tools/ai/score_raid_league.py) requires at least 20 complete families and 80% coverage across all frozen opponents. Use at least 10,000 family bootstrap draws. Promotion requires a positive lower 95% bound for win improvement, no increase in mean stars conceded and passing the opponent and missing-outcome checks.

## Replay and position review

```bash
python3 -B tools/replay/view_battle_replay.py .local/ai-arena/baseline/raid-000001.json
```

Open the HTML, press Space to pause and use the arrows to step. Inspect positions with `ai_arena --position` or `--self-play-position`. Use `review_line` to check legality and `value_fork_actions` to compare two replies.
