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

An optional `"teacher": {"depth": 32, "prioritize_win": true}` sets the search limit in plies (1–32) and gives the first star more weight. The returned `teacher.search.simulation_depths` counts actual depths for sampled decisions. To start mid-raid, supply `teacher.rule_prefix` with verified native replay steps against the rule defender. Only subsequent self-play supplies training examples. Use `--settled-choices` in the trainer to keep decisions with alternatives and an official result.

Set `teacher.widening_divisor` to a positive integer D to admit at most `1 + floor(sqrt(N / D))` distinct moves after N prior visits at each node. Zero disables the limit. With `teacher.avoid_repetition`, self-play can replace a move leading to a third visit with a searched continuation. It never forces Finish or rewrites visit counts. Set `teacher.repetition_probes` to 1–64 to evaluate unvisited moves in prior order when all searched continuations repeat or finish. Zero disables probes. The trainer skips positions marked `repetition_rescue` because their recorded visits omit the escape move. In `teacher.repetitions`, redirects include rescues and exits count moves.

Set `teacher.objective_inputs` to export 16 raid features alongside each position. Train with `--objective-value` to initialize or resume a standalone 135-input value head. For a fixed budget use `--value-steps N` instead of epochs. Each step samples 64 settled choices with replacement, first by game and then by turn, and leaves the policy unchanged. Add `--defence-only` to sample defence turns.

In two-sided self-play, `teacher.strategic_cleanup` hands the attack to the Headquarters strategy once the HQ and all active defenders are gone. Cleanup uses the remaining ply budget. `--continue-stalled` allows 256 extra plies. Use `--use-continuations` in the trainer to label earlier decisions with the official result. Cleanup moves never enter the training set.

### PvP regression checks

Use `--raid-native-replay` to verify recorded commands and payouts. Add `--audit-search-coverage` to inspect explored replies. Use `--raid-defence-stress` for full matches against frozen attackers on identical deployments. Freeze the seed, budgets, arena, pack and checkpoints. Check command digests across hosts with [the CPU benchmark](../tools/ai/bench_raid_cpu.py).

A defence win means zero attacker stars at official settlement. Report wins, stars, honor, headquarters losses, unresolved games and p95 latency. Exclude repetitions and time limits from outcome labels. Pair results by start and opponent, then resample whole layout families for intervals.

### Paired defence training

For [beam search](../tools/ai/search_raid_lines.py), supply one attacker and one native Siege defender to `--raid-defence-stress` with `digest_commands` and a `defence_line` array of 1–32 entries from `STEPS`. Each entry is resolved on the current board. Keep the same opponents throughout selection and freeze the choice before controls. For the [binary win predictor](../tools/ai/train_raid_defence_win.py), combine the returned frames and official settlement with `split`, `family` and `attack_sha256` in JSONL. Its checkpoint is for offline evaluation.

For [paired training](../tools/ai/train_raid_line_pairs.py), record four proposals followed by `stock`. Run `isolate_replies` separately per start and opponent, then settle any missing paths with the same controller. Include `start_digest`, `defence_sha256` and the full command `digest` in each training row. Only comparisons with stock play after the fork teach individual actions by default.

[Mine defensive wins](../tools/ai/mine_raid_rescues.py) from compressed training menus with `start_digest`, prefix and checkpoint identities. The same replacement must win against every observed opponent at that decision. Use `--min-opponents 2` to require two or more. Since 0.5.0, earned stars survive the loss of the last attacker. Use `--before-first-star` to restrict older data to decisions before the first star.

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

For [two-sided command training](../tools/ai/run_raid_line_cycle.py), call `run_self_play` with a private adapter. Train the attack against the current defence, then collect isolated replies against the new attack. Keep tuning families inside the training split. Freeze a 3 × 3 roster of reference, parent and candidate checkpoints before each tournament. Score each side against the two frozen opponents. The candidate matchup is diagnostic.

For [native value training](../tools/ai/train_raid_line_value.py), request `line_value=true` with a stock `defence_line`. Fit both sides from official payouts, tune on separate families and pass the selected value file to the native defender. Keep the attacking evaluator fixed. Verify exported predictions and evaluate actual play on a third set of families.

For [full defence policy training](../tools/ai/train_raid_full_policy.py), use a stock `defence_line` with `line_value=true` for up to 480 replies. Set `line_teacher` with a budget of 24–512 simulations and up to six [sampled replies](../tools/ai/raid_horizon.py). Optional [proposal weights](../tools/ai/train_raid_proposals.py) nominate up to four additional moves. Keep the final reply and all teacher positions when compacting a line. Record `sampled_replies`, [validate visits](../tools/ai/raid_search_targets.py) and verify the full command prefix before comparing alternative replies. With `guard_search=True` and `rank_changes=True`, pass `train_families` and `teacher_trials` as family IDs and matched triples of family, stock payout and teacher payout. Imitation requires evidence of better play on training families.

For [attack training](../tools/ai/train_raid_attack_mix.py), call [collection](../tools/ai/collect_raid_attack.py) with `phase_samples=6`, `search_targets=True` and `turns=960` to sample across the actual game. Set `extra_finish=True` to replay a legal exit alongside the original pair. Keep `finish_pairs` when compacting the record. Use `guard_stars=True` to check the policy change before and after the first star on separate tuning families. Use `probe_policy="diverse"` for a different tactical alternative. Set `separate_exits=True` in both the tuning window and fit to score continuations separately from exits.

Fit the [attacker's search value](../tools/ai/raid_attack_value.py) on settled lines with a matching unit encoder. Pin both files for each attacker. Compare policy alone, value alone and both against the parent on the same tuning starts before opening the tournament. Use [early defence lines](../tools/ai/raid_early_lines.py) to compare a second change against a stock reply following the same first change.

Use [separate defence comparisons](../tools/ai/raid_defence_pairs.py) for changes of winner and reductions in stars conceded. Only changes of winner count towards the [tuning window](../tools/ai/raid_tuning_window.py) minimum. Preserve both rankings when selecting defence weights. [Measure transfer](../tools/ai/raid_transfer.py) before fitting on fresh training families. [Rotate training opponents](../tools/ai/raid_lineage.py), freeze tournament opponents and confirm promotions on a second disjoint panel.

Pin the simulator digest to each replay cohort. After a rules change, generate fresh outcomes for both sides. Use `guard_search=True` with held-out menus and `search_weight=0` to limit policy drift without copying search visits. If `propose=True`, test provisional weights in full tuning games before validation. [Compare each update](../tools/ai/raid_progress.py) with its actual training parent on identical starts and frozen opponents. Keep unchanged learner weights unless transfer requires rollback.

To check repeated positions, set `repetition_visits` (3–12, default 3) and the same ply limit for all entrants. Values above 3 retain both controllers and their history. Disable forced settlement and repetition challenges. Count only official payouts.

For [defence-only cycles](../tools/ai/run_raid_line_cycle.py), [balance unseen families](../tools/ai/plan_raid_line_cycle.py) by pre-game attributes before collecting labels. Supply a private adapter that freezes both checkpoints, layouts and archived attacks before validation. Every panel must pass the strict gate for the child to become the next laboratory parent. Keep validation families out of future training and evaluation.

The [strict scorer](../tools/ai/score_raid_league.py) requires at least 20 complete families and 80% coverage across all frozen opponents. Use at least 10,000 family bootstrap draws. Promotion requires a positive lower 95% bound for win improvement, no increase in mean stars conceded and passing the opponent and missing-outcome checks.

## Replay and position review

```bash
python3 -B tools/replay/view_battle_replay.py .local/ai-arena/baseline/raid-000001.json
```

Open the HTML, press Space to pause and use the arrows to step. Inspect positions with `ai_arena --position` or `--self-play-position`. Use `review_line` to check legality and `value_fork_actions` to compare two replies.
