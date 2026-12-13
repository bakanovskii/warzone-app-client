"""Learn and run a two-stage deployment search using short, observable openings."""

import argparse
import json
import subprocess
from pathlib import Path

import torch
from raid_deployment_features import features as static_features
from raid_prefix_features import features as early_features
from search_raid_deployment import choose
from train_raid_deployment import fit, lines


def preview_row(start, moves, plies):
    return dict(
        family=start["family"],
        placement=start["placement"],
        features=static_features(start["mission"], start["position"])
        | early_features(start["position"], moves, plies),
    )


def training_rows(records, opponent, plies):
    for row in records:
        if row.get("duplicate_of") is not None:
            continue
        if row["preview_opponent"] != opponent:
            raise ValueError("Mixed scouting policies")
        trace = row["moves"]
        if not 0 <= row["plies"] <= 640 or (
            row["plies"] < 640 and row["termination"] == "turn_limit"
        ):
            raise ValueError("Training requires complete raids")
        if not min(plies, row["plies"]) <= len(trace) <= row["plies"] or any(
            t["ply"] != n for n, t in enumerate(trace[:plies], 1)
        ):
            raise ValueError("Missing or sparse prefix")
        yield dict(
            preview_row(row, trace, plies),
            split=row["split"],
            matchup=row["matchup"],
            payout=row["payout"],
            termination=row["termination"],
            settled_at_stop=row.get("settled_at_stop", False),
        )


def simulate(command, group, opponent, cap):
    """Batch independent starts. A unique request ID guards against swapped responses."""
    cmd = list(command)
    if cmd[1] != "--raid-defence-stress" or not 1 <= cap <= 640:
        raise ValueError("Invalid raid preview command")
    cmd[4] = str(cap)
    requests = []
    for i, r in enumerate(group, 1):
        requests.append(
            dict(
                raid=i,
                mission=r["mission"],
                position=r["position"],
                strategy_trace=["archive_handoff", opponent],
                archive_opening_turns=320,
                repetition_challenges=1,
            )
        )
    proc = subprocess.run(
        cmd,
        input="".join(json.dumps(r, separators=(",", ":")) + "\n" for r in requests),
        text=True,
        capture_output=True,
        timeout=1400,
        check=True,
    )
    results = []
    for i, line in enumerate(proc.stdout.splitlines(), 1):
        response = json.loads(line)
        o = response["outcome"]
        moves = response["moves"]
        if (
            response["raid"] != i
            or not 0 <= o["plies"] <= cap
            or len(moves) != o["plies"]
            or any(t["ply"] != n for n, t in enumerate(moves, 1))
            or o.get("settled_at_stop")
            or (o["termination"] == "terminal") != (o["payout"] is not None)
        ):
            raise ValueError("Inconsistent outcome or sparse trace from the preview opponent")
        results.append(
            (dict(termination=o["termination"], payout=o["payout"], plies=o["plies"]), moves)
        )
    if len(results) != len(group):
        raise ValueError("Missing preview results")
    return results


def preview_search(group, model, opponent, plies, budget, run):
    """Play the original first, then rank short trials and verify the shortlist."""
    unique = [r for r in group if r.get("duplicate_of") is None]
    rows = {r["placement"]: r for r in unique}
    if (
        not 0 < plies < 640
        or budget < 1
        or "original" not in rows
        or len(unique) != len(rows)
        or len({r["family"] for r in group}) != 1
    ):
        raise ValueError("Expected distinct candidates and a positive search budget")
    original = rows["original"]
    ((initial, _),) = run([original], 640)
    full = {"original": initial}
    alternatives = [r for r in unique if r["placement"] != "original"]
    trial_cost = {}
    if alternatives and budget > 1 and (initial["payout"] or {}).get("stars") != 3:
        traces = run(alternatives, plies)
        vectors = []
        results = {}
        for r, (result, moves) in zip(alternatives, traces, strict=True):
            k = r["placement"]
            trial_cost[k] = result["plies"]
            results[k] = (result, moves)
            vectors.append(preview_row(r, moves, plies))
        ranks = model.rank(vectors)
        for k in sorted(ranks, key=lambda k: (-ranks[k], k))[: budget - 1]:
            result, moves = results[k]
            if result["termination"] == "turn_limit":
                ((result, continued),) = run([rows[k]], 640)
                if continued[: len(moves)] != moves:
                    raise ValueError("Full simulation diverged from the preview")
            else:
                trial_cost.pop(k)
            full[k] = result
            if (result["payout"] or {}).get("stars") == 3:
                break
    chosen = choose(list(full), full)
    selected = {k: rows[chosen][k] for k in ("raid", "mission", "position", "family", "placement")}
    log = [
        dict(t, family=selected["family"], placement=k, matchup=opponent) for k, t in full.items()
    ]
    log[0].update(preview_calls=len(trial_cost), preview_plies=sum(trial_cost.values()))
    return selected, log


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plies", type=int, default=16)
    parser.add_argument("--opponent", required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--seed", type=int, default=121251)
    parser.add_argument("input", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if not 0 < args.plies < 640:
        parser.error("Choose between 1 and 639 preview plies")
    torch.set_num_threads(2)
    rows = training_rows(lines(args.input), args.opponent, args.plies)
    model, stats = fit(rows, device=args.device, seed=args.seed)
    model.update(preview_opponent=args.opponent, preview_plies=args.plies)
    args.output.write_text(json.dumps(model, allow_nan=False))
    print(json.dumps(stats))


if __name__ == "__main__":
    main()
