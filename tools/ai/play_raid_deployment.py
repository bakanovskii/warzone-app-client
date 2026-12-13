"""Simulate deployment alternatives on demand and emit one start per unseen matchup."""

import argparse
import json
import subprocess
from collections.abc import Mapping
from concurrent.futures import ThreadPoolExecutor
from itertools import groupby, islice
from pathlib import Path

from search_raid_deployment import choose_robust, shortlist
from train_raid_deployment import Selector, lines


def ordered_candidates(group, model, opening_model, budget):
    """Optionally retain the old eight-plan order before evaluating the wider menu."""
    rows = [r for r in group if r.get("duplicate_of") is None]
    scores = model.rank(rows)
    if opening_model is None:
        return shortlist(scores, budget)
    prefix = [r for r in group[:8] if r.get("duplicate_of") is None]
    initial = opening_model.rank(prefix)
    order = shortlist(initial, budget)
    rest = sorted(scores.keys() - initial.keys(), key=lambda k: (-scores[k], k))
    return (order + rest)[:budget]


class Trials(Mapping):
    """Resolve each candidate once, only when the search needs this matchup."""

    def __init__(self, names, simulate):
        self.names = names
        self.simulate = simulate
        self.completed = {}

    def __len__(self):
        return len(self.names)

    def __iter__(self):
        return iter(self.names)

    def __contains__(self, key):
        return key in self.names

    def __getitem__(self, key):
        if key not in self.names:
            raise KeyError(key)
        if key not in self.completed:
            self.completed[key] = self.simulate(key)
        return self.completed[key]


def play(group, order, opponents, simulate):
    if not opponents or len(set(opponents)) != len(opponents):
        raise ValueError("Expected distinct sparring policies")
    by_name = {r["placement"]: r for r in group}
    if len(group) != len(by_name) or len({r["family"] for r in group}) != 1:
        raise ValueError("Expected one family with unique deployment names")
    if any(by_name[k].get("duplicate_of") is not None for k in order):
        raise ValueError("Only evaluate distinct deployment states")
    panel = {op: Trials(order, lambda k, op=op: simulate(by_name[k], op)) for op in opponents}
    chosen = choose_robust(order, panel, prune=True)
    start = {k: by_name[chosen][k] for k in ("raid", "family", "placement", "mission", "position")}
    trials = [
        dict(outcome, family=start["family"], placement=k, matchup=op)
        for op, table in panel.items()
        for k, outcome in table.completed.items()
    ]
    return start, trials


def evaluate(command, row, opponent):
    request = {k: row[k] for k in ("raid", "mission", "position")}
    request.update(strategy_trace=["archived_attack", opponent], repetition_challenges=1)
    proc = subprocess.run(
        command,
        input=json.dumps(request) + "\n",
        text=True,
        capture_output=True,
        check=True,
        timeout=1400,
    )
    response = json.loads(proc.stdout)
    if response["raid"] != request["raid"]:
        raise ValueError("Arena returned the wrong raid")
    o = response["outcome"]
    return dict(
        payout=o["payout"],
        termination=o["termination"],
        settled_at_stop=o.get("settled_at_stop", False),
        plies=o["plies"],
    )


def grouped(path):
    seen = set()
    for f, group in groupby(lines(path), key=lambda r: r["family"]):
        if f in seen:
            raise ValueError("Group all placements of each family together")
        seen.add(f)
        yield list(group)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("arena", "pack", "value", "policy", "attack", "lineup", "attack-value", "model"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument(
        "--opening-model", type=Path, help="Rank the first eight placements separately"
    )
    parser.add_argument("--opponent", action="append", required=True)
    parser.add_argument(
        "--budget",
        type=int,
        help="Full trials per opponent (default 3 with previews, 32 otherwise)",
    )
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("starts", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    raw = json.loads(args.model.read_text())
    model = Selector(raw)
    preview = raw.get("preview_plies", 0)
    if args.budget is None:
        args.budget = 3 if preview else 32
    if preview and (args.opponent != [raw["preview_opponent"]] or args.opening_model):
        parser.error("Use only the trained preview opponent and omit --opening-model")
    opening = Selector(json.loads(args.opening_model.read_text())) if args.opening_model else None
    lineup = {e["name"] for e in json.loads(args.lineup.read_text())}
    if not set(args.opponent) <= lineup or args.jobs < 1 or args.budget < 1:
        parser.error("Use positive limits and opponents in the specified lineup")
    command = [
        args.arena.resolve(),
        "--raid-defence-stress",
        args.pack,
        "64",
        "640",
        args.value,
        args.policy,
        args.attack,
        args.lineup,
        args.attack_value,
        args.attack,
        "--attack-budget",
        "48",
    ]

    def run(group):
        if preview:
            from preview_raid_deployment import preview_search, simulate

            return preview_search(
                group,
                model,
                args.opponent[0],
                preview,
                args.budget,
                lambda batch, limit: simulate(command, batch, args.opponent[0], limit),
            )
        order = ordered_candidates(group, model, opening, args.budget)
        return play(group, order, args.opponent, lambda r, o: evaluate(command, r, o))

    args.out.mkdir(parents=True, exist_ok=False, mode=0o700)
    with (
        ThreadPoolExecutor(args.jobs) as pool,
        (args.out / "selected.jsonl").open("w") as selected,
        (args.out / "trials.jsonl").open("w") as log,
    ):
        source = grouped(args.starts)
        # Limit outstanding full boards even when running on a large archive.
        while batch := list(islice(source, args.jobs * 2)):
            for start, trials in pool.map(run, batch):
                print(json.dumps(start, separators=(",", ":")), file=selected, flush=True)
                for t in trials:
                    print(json.dumps(t, separators=(",", ":")), file=log)


if __name__ == "__main__":
    main()
