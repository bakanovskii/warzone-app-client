"""Fit opening rankers from grouped, matched continuations on TRAIN families."""

import argparse
import gzip
import hashlib
import json
from itertools import chain
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_pairs as pairs
else:
    import raid_landing_pairs as pairs


def read(path):
    with gzip.open(path) as f:
        yield from map(json.loads, f)


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def samples(roots, groups, excluded):
    """Use only the requested groups. Additional roots such as pilots have no label."""
    grouped = {}
    for r in groups:
        f = r["family"]
        if not f or f in grouped or f in excluded:
            raise ValueError("Empty, duplicate or excluded family")
        grouped[f] = r
    lookup = {f: {} for f in grouped}
    for r in roots:
        f = r["family"]
        if f not in lookup:
            continue
        if r["index"] != grouped[f]["index"] or r["name"] in lookup[f]:
            raise ValueError("Duplicate or misaligned opening")
        lookup[f][r["name"]] = r["input"]
    for f, group in grouped.items():
        # A proposed layout may have no rollout. Forced first orders may
        # share a root, but are interventions and have no root of their own.
        played = {name for r in group["series"] for name in r["games"]}
        boards = {k: v for k, v in lookup[f].items() if k in played}
        names = sorted(boards)
        labels = list(pairs.comparisons(group["series"], names))
        if labels:
            yield f, boards, labels


def materialize(rows, parent):
    """Give each family the same total weight even when menus or budgets differ."""
    boards = []
    a, b, w, y = [], [], [], []
    families = []
    matched = 0
    for family, inputs, labels in rows:
        names = sorted(inputs)
        ids = {n: j + len(boards) for j, n in enumerate(names)}
        boards.extend(inputs[n] for n in names)
        families.append(family)
        for left, right, p, n in labels:
            a.append(ids[left])
            b.append(ids[right])
            y.append(p)
            w.append(1 / len(labels))
            matched += n
    if not families or len(families) != len(set(families)):
        raise ValueError("Empty dataset or duplicate training family")
    x = torch.cat([pairs.features(parent, boards[i : i + 32]) for i in range(0, len(boards), 32)])

    def tensor(v):
        return torch.as_tensor(np.asarray(v), device=x.device)

    return dict(
        x=x,
        a=tensor(a),
        b=tensor(b),
        p=tensor(y),
        w=tensor(w).float() / len(families),
        families=families,
        matched=matched,
    )


def fit(data, variant, seed, steps):
    if steps < 1:
        raise ValueError("Expected positive update count")
    torch.manual_seed(seed)
    x = data["x"]
    m = pairs.PairRanker(variant).to(x.device)
    m.normalize_from(x)
    a, b = x[data["a"]], x[data["b"]]
    optimizer = torch.optim.AdamW(m.parameters(), lr=0.003, weight_decay=0.03)
    curve = []
    for _ in range(steps):
        loss = (-(m(a, b).log_softmax(-1) * data["p"]).sum(-1) * data["w"]).sum()
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(m.parameters(), 1, error_if_nonfinite=True)
        optimizer.step()
        curve.append(loss.detach())
    return m.eval(), torch.stack(curve).cpu().tolist()


def save(path, model, parent_sha):
    torch.save(
        dict(
            schema=pairs.SCHEMA, variant=model.variant, parent=parent_sha, model=model.state_dict()
        ),
        path,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("parent", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--data", type=Path, nargs=2, action="append", required=True, metavar=("ROOTS", "GROUPS")
    )
    parser.add_argument("--exclude", type=Path, action="append", default=[])
    parser.add_argument("--variant", choices=pairs.VARIANTS, default="tactical")
    parser.add_argument("--seed", type=int, default=241270)
    parser.add_argument("--steps", type=int, default=48)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    args = parser.parse_args()
    torch.set_num_threads(1)
    if args.device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.42)
    torch.use_deterministic_algorithms(True)
    excluded = {r["family"] for path in args.exclude for r in read(path)}
    parent = pairs.value.load(args.parent, args.device)
    rows = chain.from_iterable(samples(read(x), read(y), excluded) for x, y in args.data)
    data = materialize(rows, parent)
    args.output.mkdir(parents=True, exist_ok=False)
    m, curve = fit(data, args.variant, args.seed, args.steps)
    path = args.output / "pairs.pt"
    key = sha(args.parent)
    save(path, m, key)
    loaded = pairs.load(path, key, args.device)
    with torch.inference_mode():
        torch.testing.assert_close(loaded.utility(data["x"]), m.utility(data["x"]))
    info = dict(
        families=data["families"],
        compared=len(data["a"]),
        matched=data["matched"],
        seed=args.seed,
        variant=args.variant,
        steps=args.steps,
        parent=key,
        checkpoint=sha(path),
        loss=curve,
    )
    (args.output / "summary.json").write_text(json.dumps(info, indent=2, allow_nan=False) + "\n")
    print(len(data["families"]), info["compared"], info["matched"], curve[-1])


if __name__ == "__main__":
    main()
