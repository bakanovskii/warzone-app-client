"""Reconstruct a fixed defence prefix from a *verified*, anonymized raid ZIP.

The arena checks every replayed response. Terminal labels come from the complete
verified record. Never supply the labels, fold, identities or search visits to
the predictor. Run at repository root with the frozen mini and G2 weights.
"""

import argparse
import gzip
import hashlib
import json
import subprocess
from collections import Counter
from pathlib import Path
from zipfile import ZipFile

if __package__:
    from .prepare_raid_population import MINI, families, layout
else:
    from prepare_raid_population import MINI, families, layout

G2 = "siege-g2-131226"
COMMANDS = ("Move", "Attack", "AttackAll", "AttackFrom", "FinishPvp", "Skip", "Surrender")


def labels(raid, sample):
    roster = raid["start"]["units"]
    terminal = {u[0]: u[3] for u in raid["steps"][-1]["observed"]}
    hp = [terminal.get(u["uid"]) for u in roster]
    hq = next(i for i, u in enumerate(roster) if u["id"] == 1000 and not u["own"])
    n = sample["command"]
    opponent = -1
    if n < len(raid["steps"]):
        action = raid["steps"][n]["command"]
        name = action if isinstance(action, str) else next(iter(action))
        opponent = COMMANDS.index(name)
    units = sample["board"]["input"]["units"]
    if len(units) != len(roster) or any(
        round(v[5] * 32) != u["hp_max"] for u, v in zip(roster, units, strict=True)
    ):
        raise ValueError("Mismatched unit order")
    return dict(
        stars=raid["payout_stars"],
        win=int(not raid["attacker_won"]),
        hq=None if hp[hq] is None else int(hp[hq] > 0),
        hp=hp,
        opponent=opponent,
    )


def capture(raid, arena, turns):
    # The G2 enum uses a built-in model without board logging. Feed the exact
    # same G2 checkpoints to the external model slot, checking step.matches.
    defender = raid["recorded_defender"]
    model = Path("server/models") / (G2 if defender == G2 else "siege-mini-v2")
    prefix = dict(raid, recorded_defender=MINI, steps=raid["steps"][:turns])
    cmd = [
        arena,
        "--raid-native-replay",
        "assets/pack",
        model / "value.json",
        model / "policy.json",
        "server/models/siege-mini-v2/plan.json",
        "--capture-board-trajectory",
    ]
    result = subprocess.run(
        cmd, input=json.dumps(prefix) + "\n", capture_output=True, check=True, timeout=60, text=True
    )
    data = json.loads(result.stdout)
    if data["matched"] != len(prefix["steps"]) or data["raid"] != raid["raid"]:
        raise ValueError("Incomplete native replay")
    frames = []
    for sample in data["samples"]:
        b = sample["board"]
        if b["input"]["globals"][0] == 0 and len(b["visits"]) > 1 and sum(b["visits"]) > 0:
            frames.append(dict(**sample, labels=labels(raid, sample)))
    return frames


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("arena", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--turns", type=int, default=4)
    args = parser.parse_args()
    digest = hashlib.sha256(args.archive.read_bytes()).hexdigest()
    verify = json.loads(args.archive.with_name("verification.json").read_text())
    if verify["sha256"] != digest or not 1 <= args.turns <= 128:
        raise ValueError("Use a verified archive and 1..128 prefix commands")
    args.out.mkdir(mode=0o700, parents=True, exist_ok=True)

    def rows():
        with ZipFile(args.archive) as z, z.open("raids.jsonl") as stream:
            for line in stream:
                yield json.loads(line)

    layouts = [layout(r["start"]) for r in rows()]
    groups = families(layouts)
    splits = {}
    stats = Counter()
    for r, x in zip(rows(), layouts, strict=True):
        tag = r["split"]
        family = groups[x]
        if splits.setdefault(family, tag) != tag:
            raise ValueError("Layout family in multiple splits")
        if r["recorded_defender"] not in (MINI, G2):
            stats["no_teacher"] += 1
            continue
        path = args.out / f"{int(r['raid']):06}.json.gz"
        meta = dict(
            family=family,
            split=tag,
            raid=r["raid"],
            source=digest,
            turns=args.turns,
            defender=r["recorded_defender"],
        )
        if path.exists():
            with gzip.open(path) as f:
                existing = json.load(f)
            frames = existing.pop("frames")
            if existing != meta:
                raise ValueError("Use a fresh destination")
        else:
            frames = capture(r, args.arena, args.turns)
            with gzip.open(path.with_suffix(".tmp"), "wt", compresslevel=2) as f:
                json.dump(dict(**meta, frames=frames), f, separators=(",", ":"), allow_nan=False)
            path.with_suffix(".tmp").replace(path)
        stats["replayed"] += 1
        stats[tag] += len(frames)
        stats["empty"] += int(not frames)
        if stats["replayed"] % 25 == 0:
            print(dict(stats), flush=True)
    print(dict(stats), flush=True)


if __name__ == "__main__":
    main()
