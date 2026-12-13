"""Train and compare two raid value networks with one fixed policy and one corpus."""

import argparse
import fcntl
import json
import os
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from statistics import mean

import numpy as np
import torch
from reproduce_battle_ai import RECIPE, ROOT, build_arena, fingerprint, inputs
from run_self_play import digest, read_json, write_json
from train_self_play_generations import completed_stage, model_flags, paired_interval, run
from train_self_play_value import train, value_checkpoint

GAMES, VALIDATION, PAIRS, WORKERS = 100_000, 512, 1_000, 5
TRAIN_SEED, VALIDATION_SEED, ARENA_SEED, CONFIRM_SEED = 4100001, 6200001, 8910001, 9420001
PACK = ROOT / "assets/pack"
MODELS = {k: ROOT / "training/matchups" / f"{k}.json" for k in ("value", "policy")}


def extract(arena, source, seed, cache, *, check_finish=False):
    source_hash = digest(source)
    path = cache / f"{seed}-{source_hash}.npz"
    if path.exists():
        return path
    features, targets, proven, layouts = [], [], [], set()
    with ExitStack() as stack:
        if source.suffix == ".zst":
            decoder = stack.enter_context(
                subprocess.Popen(["zstd", "-qdc", source], stdout=subprocess.PIPE)
            )
            stream = decoder.stdout
        else:
            stream = stack.enter_context(source.open("rb"))
            decoder = None
        process = stack.enter_context(
            subprocess.Popen(
                [
                    arena,
                    "--reanalyze",
                    PACK,
                    str(seed),
                    "1",
                    MODELS["value"],
                    MODELS["policy"],
                    "--value-mobility-check" if check_finish else "--value-mobility",
                ],
                stdin=stream,
                stdout=subprocess.PIPE,
            )
        )
        count = 0
        for line in process.stdout:
            game = json.loads(line)
            count += 1
            layouts.add(game["layout"])
            for position in game["positions"]:
                features.append(position["features"])
                targets.append(position["target"])
                if check_finish:
                    proven.append(position["proven"] or 0)
        if process.wait() or (decoder and decoder.wait()):
            raise ValueError(f"Native feature extraction failed for {source}")
    x = np.asarray(features, dtype=np.float32).reshape(-1, 39)
    y = np.asarray(targets, dtype=np.int64)
    if not count or not np.isfinite(x).all() or not np.isin(y, [-1, 0, 1]).all():
        raise ValueError(f"Invalid features or labels for {source}")
    with tempfile.NamedTemporaryFile(dir=cache, delete=False) as f:
        np.savez_compressed(
            f,
            x=x,
            y=y,
            proven=np.asarray(proven, dtype=np.int8),
            battles=count,
            layouts=sorted(layouts),
        )
    Path(f.name).replace(path)
    return path


def collect(paths, expected):
    chunks, labels, layouts, battles = [], [], set(), 0
    for path in paths:
        with np.load(path) as data:
            chunks.append(data["x"])
            labels.append(data["y"])
            layouts.update(data["layouts"].tolist())
            battles += int(data["battles"])
            if battles % 10_000 == 0:
                print(f"Encoded {battles:,}/{expected:,} games", flush=True)
    if battles != expected:
        raise ValueError(f"Expected {expected} battles, got {battles}")
    return np.concatenate(chunks), np.concatenate(labels), layouts


def corridor_positions(arena, replay):
    """Two solved synthetic starts: three hits to kill a stationary guard, two to lose."""
    game = read_json(replay)
    mission, board = game["mission"], game["initial"]
    mission.update(fog=[20, 25, 8, 1], locked=[], obstacles=[], map_data=[])
    raider = next(u for u in board["units"] if u["own"] and u["kind"] == "unit")
    guard = next(u for u in board["units"] if u["enemy"] and u["kind"] == "unit")
    for unit, ident, x, hp, attack, reach, speed in (
        (raider, 2009, 23, 9, 4, 4, 2),
        (guard, 2011, 22, 10, 5, 3, 0),
    ):
        unit.update(
            id=ident,
            x=x,
            y=25,
            hp=hp,
            hp_max=hp,
            attack=attack,
            distance=reach,
            speed=speed,
            heavy=True,
            ability=0,
        )
    board["units"] = [raider, guard]
    request = dict(
        format="warzone-lab-playtest-v1",
        turn=board["energy"],
        mission=mission,
        position=board,
        objective="elimination",
        review_side="attack",
        review_line=[],
        value_inputs=True,
    )
    lines = []
    for x in (23, 21):
        raider["x"] = x
        lines.append(json.dumps(request))
    output = subprocess.check_output(
        [arena, "--self-play-position", PACK, MODELS["value"], MODELS["policy"]],
        input="\n".join(lines) + "\n",
        text=True,
    )
    win, loss = map(json.loads, output.splitlines())
    if win["base"] != loss["base"] or not win["mobility"][1] > loss["mobility"][1] == 0:
        raise ValueError(
            "The synthetic winning exit and trapped position should differ only in mobility inputs"
        )
    return np.asarray([r["base"] + r["mobility"] for r in (win, loss)], dtype=np.float32)


def fit(out, arena, corpus, validation):
    cache = out / "features"
    cache.mkdir(exist_ok=True)
    snapshot = read_json(corpus / "snapshots" / f"{GAMES:07d}.json")
    with ThreadPoolExecutor(WORKERS) as pool:
        paths = pool.map(
            lambda name: extract(arena, corpus / name, TRAIN_SEED, cache), snapshot["shards"]
        )
        x, y, layouts = collect(paths, GAMES)
    validation_rows = extract(arena, validation, VALIDATION_SEED, cache, check_finish=True)
    vx, vy, validation_layouts = collect([validation_rows], VALIDATION)
    with np.load(validation_rows) as data:
        proven = data["proven"]
    certified = proven != 0
    if not layouts.isdisjoint(validation_layouts):
        raise ValueError("Validation and training layouts overlap")
    parent = read_json(MODELS["value"])
    corridor = corridor_positions(arena, validation.with_name("raid-000001.json"))

    def needs_second_move(features):
        return (features[:, 33] > features[:, 34]) | (features[:, 37] > features[:, 38])

    two_moves = needs_second_move(vx)
    report = {
        "battles": GAMES,
        "positions": len(y),
        "training_sha256": fingerprint(
            [(name, digest(corpus / name)) for name in snapshot["shards"]]
        ),
        "validation_sha256": digest(validation),
        "validation_positions": len(vy),
        "proven_wins": int((proven == 1).sum()),
        "proven_losses": int((proven == -1).sum()),
        "training_positions_in_fire": int(np.any(x[:, 31:] != 0, axis=1).sum()),
        "training_positions_needing_second_move": int(needs_second_move(x).sum()),
        "validation_positions_needing_second_move": int(two_moves.sum()),
        "training_layouts": sorted(layouts),
        "validation_layouts": sorted(validation_layouts),
    }
    for name, width, fmt in (("control", 31, 2), ("candidate", 39, 3)):
        model = train((x[:, :width], y), 3, TRAIN_SEED, 0.0005, parent, shuffle_seed=TRAIN_SEED)
        with torch.no_grad():
            probs = model(torch.from_numpy(vx[:, :width])).softmax(dim=1).numpy()
            paired = model(torch.from_numpy(corridor[:, :width])).softmax(dim=1).numpy()
        path = out / f"{name}.json"
        write_json(path, value_checkpoint(model, GAMES, fmt, width, parent))
        estimate = probs[:, 2] - probs[:, 0]
        report[name] = {
            "validation_mse": float(np.mean((estimate - vy) ** 2)),
            "second_move_mse": float(np.mean((estimate[two_moves] - vy[two_moves]) ** 2))
            if two_moves.any()
            else None,
            "corridor_win_loss_estimates": (paired[:, 2] - paired[:, 0]).tolist(),
            "proven_mse": float(np.mean((estimate[certified] - proven[certified]) ** 2))
            if certified.any()
            else None,
            "proven_outcome_sign_correct": int(
                (np.sign(estimate[certified]) == proven[certified]).sum()
            ),
            "sha256": digest(path),
        }
        print(f"{name} trained: {report[name]}", flush=True)
    return report


def tournament(out, arena, name, weights, opponent, seed):
    folder = out / name
    folder.mkdir(exist_ok=True)

    def batch(first):
        path = folder / f"{first:04d}.json"
        if path.exists():
            return read_json(path)
        with tempfile.TemporaryDirectory(dir=folder, prefix=".working-") as tmp:
            flags = (
                ["--opponent-rules"]
                if opponent is None
                else model_flags({**MODELS, "value": opponent}, "opponent-")
            )
            run(
                arena,
                "--self-play",
                PACK,
                100,
                tmp,
                "--start-at",
                2 * first + 1,
                "--suite",
                "blind",
                "--objective",
                "raid",
                "--random-deployment",
                "--seed",
                seed,
                "--simulations",
                64,
                *model_flags({**MODELS, "value": weights}),
                *flags,
                stdout=subprocess.DEVNULL,
            )
            rows = []
            with (Path(tmp) / "games.jsonl").open("rb") as f:
                for line in f:
                    g = json.loads(line)
                    rows.append(
                        [
                            g["battle_number"],
                            g["variation"],
                            g["layout"],
                            g["candidate_side"],
                            g["attacker_value"],
                            g["termination"],
                        ]
                    )
            if [r[0] for r in rows] != list(range(2 * first + 1, 2 * first + 101)):
                raise ValueError("Incomplete tournament batch")
            row = {"games": rows, "timings": read_json(Path(tmp) / "report.json")["planning_time"]}
        write_json(path, row)
        print(f"{name}: openings {first + 1}–{first + 50}", flush=True)
        return row

    with ThreadPoolExecutor(WORKERS) as pool:
        batches = list(pool.map(batch, range(0, PAIRS, 50)))
    games = [g for b in batches for g in b["games"]]
    points = [(1 + (g[4] or 0) * (1 if g[3] == "attack" else -1)) / 2 for g in games]
    if any(
        a[1:3] != b[1:3] or {a[3], b[3]} != {"attack", "defence"}
        for a, b in zip(games[::2], games[1::2], strict=True)
    ):
        raise ValueError("Tournament openings did not swap sides")
    groups = defaultdict(list)
    for g, p in zip(games, points, strict=True):
        groups[g[1]].append(p)
    interval = paired_interval([mean(values) for values in groups.values()])

    def avg_ms(label):
        stats = [b["timings"][label] for b in batches]
        return sum(s["mean_ms"] * s["decisions"] for s in stats) / sum(
            s["decisions"] for s in stats
        )

    report = {
        "games": len(games),
        "points": interval.pop("difference"),
        **interval,
        "results": dict(
            Counter("win" if p == 1 else "loss" if p == 0 else "draw_or_limit" for p in points)
        ),
        "by_side": {
            s: mean(p for g, p in zip(games, points, strict=True) if g[3] == s)
            for s in ("attack", "defence")
        },
        "mean_move_ms": {k: avg_ms(k) for k in batches[0]["timings"]},
    }
    write_json(folder / "report.json", report)
    return report, {tuple(g[:4]): p for g, p in zip(games, points, strict=True)}


def experiment(out):
    arena = build_arena()
    settings = dict(
        games=GAMES,
        validation=VALIDATION,
        pairs=PAIRS,
        jobs=WORKERS,
        train_seed=TRAIN_SEED,
        validation_seed=VALIDATION_SEED,
        arena_seed=ARENA_SEED,
        confirm_seed=CONFIRM_SEED,
        simulations=16,
        tournament_simulations=64,
        epochs=3,
        learning_rate=0.0005,
    )
    reference = read_json(RECIPE)
    recipe = {k: reference[k] for k in ("baseline", "weights_sha256", "scene_sha256")}
    provenance = inputs(recipe, settings, MODELS, PACK, arena)
    manifest = out / "inputs.json"
    if manifest.exists() and read_json(manifest) != provenance:
        raise ValueError(f"Experiment inputs changed. Use a fresh --out instead of {out}")
    write_json(manifest, provenance)
    corpus = out / "self-play"
    run(
        sys.executable,
        "-B",
        ROOT / "tools/ai/run_self_play.py",
        "--out",
        corpus,
        "--arena",
        arena,
        "--pack",
        PACK,
        "--battles",
        GAMES,
        "--jobs",
        WORKERS,
        "--shard-size",
        1000,
        "--seed",
        TRAIN_SEED,
        "--simulations",
        16,
        "--objective",
        "raid",
        "--suite",
        "matchups",
        "--compact",
        *model_flags(MODELS),
    )

    def validation(work):
        run(
            arena,
            "--self-play",
            PACK,
            VALIDATION,
            work,
            "--suite",
            "validation",
            "--objective",
            "raid",
            "--random-deployment",
            "--seed",
            VALIDATION_SEED,
            "--simulations",
            16,
            "--compact",
            *model_flags(MODELS),
            stdout=subprocess.DEVNULL,
        )
        return read_json(work / "report.json")

    completed_stage(out / "validation", validation)
    fit_report = out / "fit.json"
    if not fit_report.exists():
        print("Encoding positions and training both value networks", flush=True)
        write_json(fit_report, fit(out, arena, corpus, out / "validation/games.jsonl"))
    training = read_json(fit_report)
    control, candidate = (out / f"{name}.json" for name in ("control", "candidate"))
    if any(digest(out / f"{k}.json") != training[k]["sha256"] for k in ("control", "candidate")):
        raise ValueError("Trained weights differ from fit.json")
    result = {"fit": training, "policy_sha256": digest(MODELS["policy"])}
    result["against_control"], _ = tournament(
        out, arena, "against-control", candidate, control, ARENA_SEED
    )
    models = {"candidate": candidate, "control": control, "matchups": MODELS["value"]}
    rules = {}
    for label, weights in models.items():
        if label != "matchups":
            result[label + "_against_parent"], _ = tournament(
                out, arena, label + "-parent", weights, MODELS["value"], ARENA_SEED
            )
        result[label + "_against_rules"], rules[label] = tournament(
            out, arena, label + "-rules", weights, None, ARENA_SEED
        )

    def rules_gate(challenger, reference):
        new, previous = rules[challenger], rules[reference]
        if new.keys() != previous.keys():
            raise ValueError("Rules matches do not share the same openings")
        groups = defaultdict(list)
        for k in new:
            if k[-1] == "defence":
                groups[k[1]].append(new[k] - previous[k])
        defence = paired_interval([mean(v) for v in groups.values()])
        passed = (
            defence["difference"] >= 0
            and defence["lower_95"] >= -0.02
            and mean(new.values()) >= mean(previous.values())
        )
        return {"passed": passed, "defence_delta": defence}

    gates = {
        f"{a}_vs_{b}": rules_gate(a, b)
        for a, b in (("candidate", "control"), ("candidate", "matchups"), ("control", "matchups"))
    }
    result["rules_gates"] = gates
    candidate_passes = (
        result["against_control"]["lower_95"] > 0.5
        and result["candidate_against_parent"]["lower_95"] > 0.5
        and gates["candidate_vs_control"]["passed"]
        and gates["candidate_vs_matchups"]["passed"]
    )
    control_passes = (
        result["control_against_parent"]["lower_95"] > 0.5
        and gates["control_vs_matchups"]["passed"]
    )
    selected = "candidate" if candidate_passes else "control" if control_passes else None
    result["selected_for_confirmation"] = selected
    if selected is not None:
        result["confirmation"], _ = tournament(
            out, arena, selected + "-confirmation", models[selected], MODELS["value"], CONFIRM_SEED
        )
    result["champion"] = (
        selected if selected and result["confirmation"]["lower_95"] > 0.5 else "matchups"
    )
    write_json(out / "report.json", result)
    print(json.dumps(result, indent=2), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / ".local/ai-arena/value-mobility")
    out = parser.parse_args().out.resolve()
    os.chdir(ROOT)
    out.mkdir(parents=True, exist_ok=True)
    with (out / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        experiment(out)


if __name__ == "__main__":
    main()
