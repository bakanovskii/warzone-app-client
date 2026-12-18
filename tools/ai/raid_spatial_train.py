"""Fixed-budget, paired spatial ablation on native defence prefixes.

Select an architecture on validation policy CE (mean over seeds). Compare
ablations on the same validation folds. Use --final only after fixing the
schedule. The test set is evaluated once after training and selection.
"""

import argparse
import gzip
import json
import random
import resource
import time
from collections import defaultdict
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_spatial as spatial
else:
    import raid_spatial as spatial

METRICS = (
    "policy_ce",
    "top1",
    "win_brier",
    "stars_mae",
    "hq_brier",
    "survival_brier",
    "damage_mae",
    "opponent_ce",
    "opponent_top1",
)
FOLDS = ("train", "validation", "test")


def audit(paths):
    groups = {}
    raids = set()
    source = set()
    by_fold = {k: [] for k in FOLDS}
    for path in paths:
        with gzip.open(path) as f:
            r = json.load(f)
        family, raid, tag = r["family"], r["raid"], r["split"]
        source.add((r["source"], r["turns"]))
        if groups.setdefault(family, tag) != tag or raid in raids or len(source) != 1:
            raise ValueError("Mixed archives, repeated raid or family leakage")
        raids.add(raid)
        if r["frames"]:
            by_fold[tag].append((max(len(f["board"]["visits"]) for f in r["frames"]), path))
    if not all(by_fold.values()):
        raise ValueError("Missing split")
    return by_fold, source.pop()


def prepare(paths, device, size):
    # Sort by menu length to bound padding. Keep only a minibatch on the host.
    batches = []
    keys = []
    rows = []
    for _, path in sorted(paths):
        with gzip.open(path) as f:
            r = json.load(f)
        for frame in r["frames"]:
            keys.append((r["family"], r["raid"]))
            rows.append(spatial.example(frame))
            if len(rows) == size:
                batches.append(spatial.batch(rows, device))
                rows = []
    if rows:
        batches.append(spatial.batch(rows, device))
    return batches, keys


def group(values, keys):
    """Frame -> raid -> family. Missing values carry no weight."""
    families = defaultdict(lambda: defaultdict(list))
    for (fam, rid), row in zip(keys, values, strict=True):
        families[fam][rid].append(row)

    def mean(rows):
        a = np.array(rows, dtype=np.float64)
        count = np.isfinite(a).sum(0)
        return np.divide(np.nansum(a, 0), count, out=np.full(a.shape[1], np.nan), where=count > 0)

    return {f: mean([mean(rows) for rows in raids.values()]) for f, raids in families.items()}


@torch.inference_mode()
def evaluate(net, data, heads):
    batches, keys = data
    rows = []
    net.eval()
    for x in batches:
        y = net(x)
        parts = spatial.losses(y, x)
        v = spatial.validity(x)
        p = x["p"]
        win, stars, hq, opp = x["targets"].unbind(-1)
        # Accept ties among modes of the empirical search distribution.
        top = p.gather(1, y["policy"].argmax(-1, keepdim=True)).squeeze(-1) == p.max(-1).values
        pred = y["stars"].softmax(-1) @ torch.arange(4, dtype=torch.float32, device=p.device)
        surv = spatial.mean_masked(
            (y["survival"].sigmoid() - x["survival"]).square(), x["unit_mask"]
        )
        damage = spatial.mean_masked((y["damage"] - x["damage"]).abs(), x["unit_mask"])

        def observed(s, key, v=v):
            return s.float().masked_fill(~v[key], float("nan"))

        metrics = [parts["policy"], top.float(), (y["value"].sigmoid() - win).square()]
        if heads == 7:
            metrics.extend(
                [
                    (pred - stars).abs(),
                    observed((y["hq"].sigmoid() - hq).square(), "hq"),
                    observed(surv, "survival"),
                    observed(damage, "damage"),
                    observed(parts["opponent"], "opponent"),
                    observed(y["opponent"].argmax(-1) == opp, "opponent"),
                ]
            )
        rows.append(torch.stack(metrics, -1))
    return group(torch.cat(rows).cpu().numpy(), keys)


def fit(arch, heads, seed, batches, args):
    torch.manual_seed(seed)
    net = spatial.Spatial(arch).to(args.device)
    opt = torch.optim.AdamW(net.parameters(), lr=0.002, weight_decay=0.01)
    rng = random.Random(seed)
    order = list(range(len(batches)))
    for _ in range(args.epochs):
        rng.shuffle(order)
        for i in order:
            x = batches[i]
            opt.zero_grad(set_to_none=True)
            loss = spatial.objective(spatial.losses(net(x), x), x, heads)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
            opt.step()
    if not all(torch.isfinite(p).all().item() for p in net.parameters()):
        raise ValueError("Non-finite network")
    return net


def aggregate(results):
    summary = {}
    means = {}
    for name, runs in results.items():
        by_fam = np.stack([[rows[k] for k in sorted(rows)] for rows in runs])
        means[name] = np.nanmean(by_fam, 0)
        avg = np.nanmean(means[name], 0)
        summary[name] = dict(zip(METRICS, avg.tolist(), strict=False))
    comparisons = {}
    pairs = [(f"{arch}-7", f"{arch}-2") for arch in spatial.ARCH]
    pairs.extend((f"{arch}-7", "cnn-7") for arch in spatial.ARCH[1:])
    for name, control in pairs:
        delta = means[name][:, :3] - means[control][:, :3]
        rng = np.random.default_rng(20261217)
        boot = delta[rng.integers(len(delta), size=(5000, len(delta)))].mean(1)
        comparisons[name + " minus " + control] = dict(
            zip(
                METRICS[:3],
                np.vstack([delta.mean(0), np.quantile(boot, [0.025, 0.975], axis=0)]).T.tolist(),
                strict=True,
            )
        )
    return dict(means=summary, paired_delta_ci95=comparisons)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--batch", type=int, default=24)
    parser.add_argument("--seeds", type=int, nargs="+", default=[1701, 1702, 1703])
    parser.add_argument("--final", action="store_true")
    args = parser.parse_args()
    if min(args.epochs, args.batch) < 1 or len(args.seeds) != len(set(args.seeds)):
        raise ValueError("Invalid training schedule")
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    start = time.monotonic()
    spatial.configure(args.device)
    torch.backends.cudnn.deterministic = True
    folds, (source, turns) = audit(sorted(args.data.glob("*.json.gz")))
    summary = dict(
        archive=source,
        turns=turns,
        epochs=args.epochs,
        batch=args.batch,
        seeds=args.seeds,
        torch=str(torch.__version__),
        device=args.device,
    )

    def get(fold):
        data = prepare(folds[fold], args.device, args.batch)
        batches, keys = data
        summary[fold] = dict(
            positions=len(keys),
            raids=len(set(keys)),
            families=len(set(x[0] for x in keys)),
            batches=len(batches),
        )
        print(fold, summary[fold], flush=True)
        return data

    train, keys = get("train")
    validation = get("validation")
    results = defaultdict(list)
    models = []
    for seed in args.seeds:
        for arch in spatial.ARCH:
            for heads in (2, 7):
                name = f"{arch}-{heads}"
                net = fit(arch, heads, seed, train, args)
                val = evaluate(net, validation, heads)
                results[name].append(val)
                path = args.output / f"{name}-{seed}.pt"
                torch.save(
                    dict(
                        schema=1,
                        arch=arch,
                        heads=heads,
                        seed=seed,
                        source=source,
                        model=net.state_dict(),
                    ),
                    path,
                )
                models.append((name, path))
                print(
                    name,
                    seed,
                    "val CE",
                    np.mean([v[0] for v in val.values()]),
                    "seconds",
                    round(time.monotonic() - start, 1),
                    flush=True,
                )
    del train, validation
    summary["validation"].update(aggregate(results))
    names = [f"{arch}-7" for arch in spatial.ARCH]
    best = min(names, key=lambda n: summary["validation"]["means"][n]["policy_ce"])
    summary["selected"] = f"{best}-{args.seeds[0]}.pt"
    print("Selected", summary["selected"], flush=True)

    def save():
        summary.update(
            peak_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
            cuda_reserved_bytes=torch.cuda.max_memory_reserved() if args.device == "cuda" else 0,
            seconds=time.monotonic() - start,
        )
        (args.output / "summary.json").write_text(
            json.dumps(summary, indent=2, allow_nan=False) + "\n"
        )

    save()
    if args.final:
        test = get("test")
        results = defaultdict(list)
        for name, path in models:
            ck = torch.load(path, map_location="cpu", weights_only=True)
            net = spatial.Spatial(ck["arch"]).to(args.device)
            net.load_state_dict(ck["model"])
            results[name].append(evaluate(net, test, ck["heads"]))
        summary["test"].update(aggregate(results))
        save()


if __name__ == "__main__":
    main()
