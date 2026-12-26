"""Fit matched deployment previews on disjoint training families."""

from itertools import combinations

import numpy as np
import torch

if __package__:
    from . import raid_landing_plan as plan
else:
    import raid_landing_plan as plan


def labels(names, outcomes):
    """Average each matched difference without imputing unfinished continuations."""
    if len(set(names)) != len(names) or len(names) < 2 or not outcomes:
        raise ValueError("Invalid menu")
    for result in outcomes:
        if set(result) != set(names) or any(
            x is not None and (type(x) is not int or not 0 <= x <= 3) for x in result.values()
        ):
            raise ValueError("Invalid continuation")
    for a, b in combinations(names, 2):
        pairs = [(s[a], s[b]) for s in outcomes if s[a] is not None and s[b] is not None]
        if pairs:
            yield (
                a,
                b,
                np.mean([(x - y, int(x > 0) - int(y > 0)) for x, y in pairs], axis=0),
                len(pairs),
            )


def materialize(rows, parents, excluded, chunk=12):
    """Stream previews to avoid retaining native boards during optimization."""
    if not parents or chunk < 1:
        raise ValueError("Empty parents or batch")
    batches = [[] for _ in parents]
    pending = []

    def flush():
        if pending:
            for dest, x in zip(batches, plan.features(parents, pending), strict=True):
                dest.append(x)
            pending.clear()

    families = set()
    a, b, w, y = [], [], [], []
    openings = matched = 0
    for r in rows:
        f = r["family"]
        if not f or f in families or f in excluded:
            raise ValueError("Empty, duplicate or excluded family")
        families.add(f)
        names = sorted(r["inputs"])
        targets = list(labels(names, r["outcomes"]))
        if not targets:
            raise ValueError("No complete pair")
        ids = {}
        for name in names:
            ids[name] = openings
            openings += 1
            pending.append(r["inputs"][name])
            if len(pending) == chunk:
                flush()
        for i, j, z, n in targets:
            a.append(ids[i])
            b.append(ids[j])
            w.append(1 / len(targets))
            y.append(z)
            matched += n
    flush()
    if not families:
        raise ValueError("No families")
    device = parents[0].center.device
    return dict(
        x=[torch.cat(s) for s in batches],
        families=sorted(families),
        matched=matched,
        a=torch.tensor(a, device=device),
        b=torch.tensor(b, device=device),
        w=torch.tensor(w, device=device) / len(families),
        y=torch.as_tensor(np.asarray(y), dtype=torch.float32, device=device),
    )


def fit(data, idx, variant, seed, steps=48):
    if steps < 1:
        raise ValueError("Invalid step count")
    torch.manual_seed(seed)
    x = data["x"][idx]
    m = plan.PlanRanker(variant).to(x.device)
    m.normalize_from(x)
    opt = torch.optim.AdamW(m.parameters(), lr=0.001, weight_decay=0.03)
    curve = []
    for _ in range(steps):
        scores = m(x)
        delta = scores[data["a"]] - scores[data["b"]]
        loss = ((delta - data["y"]).square().mean(1) * data["w"]).sum()
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(m.parameters(), 1, error_if_nonfinite=True)
        opt.step()
        curve.append(loss.detach())
    return m.eval(), torch.stack(curve).cpu().tolist()


def save(path, model, parent_sha):
    torch.save(
        dict(
            schema=plan.SCHEMA, variant=model.variant, parent=parent_sha, model=model.state_dict()
        ),
        path,
    )
