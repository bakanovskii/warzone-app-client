"""Fit and reload spatial continuation rankers using offline sibling games."""

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_sequence as sequence
else:
    import raid_attack_sequence as sequence


def examples(archive):
    """One feature matrix per family. Use the same settled pairs at every horizon."""
    x = archive["x"]
    stars = archive["stars"]
    available = archive["available"]
    reached = archive["reached"]
    if (
        x.ndim != 2
        or x.shape[1] != sequence.WIDTHS[-1]
        or any(a.shape != (len(x),) for a in (stars, available, reached))
        or available.dtype != bool
        or reached.dtype != bool
        or (reached & ~available).any()
        or not np.isfinite(x).all()
        or np.isinf(stars).any()
        or not np.isin(stars[~np.isnan(stars)], [0, 1, 2, 3]).all()
    ):
        raise ValueError("Invalid grouped sequence training data")
    return x, stars, reached & np.isfinite(stars)


def training_data(files, device):
    rows = []
    digest = hashlib.sha256()
    for path in files:
        digest.update(hashlib.sha256(path.read_bytes()).digest())
        with np.load(path, allow_pickle=False) as archive:
            x, stars, valid = examples(archive)
        if valid.sum() >= 2:
            rows.append((x, stars, valid))
    if not rows:
        raise ValueError("No sibling games with two complete alternatives")
    x, y, mask = [
        torch.as_tensor(np.stack(group), device=device) for group in zip(*rows, strict=True)
    ]
    return x.float(), y.float(), mask, digest.hexdigest()


def fit(x, y, mask, horizon, seed, *, epochs=8, batch=32):
    torch.manual_seed(seed)
    model = sequence.SequenceRanker(horizon).to(x.device)
    inputs = x[..., : sequence.WIDTHS[horizon]]
    model.normalize_from(inputs[mask])
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.001, weight_decay=0.05)
    losses = []
    for _ in range(epochs):
        model.train()
        order = torch.randperm(len(x), device=x.device)
        for group in order.split(batch):
            optimizer.zero_grad(set_to_none=True)
            loss = sequence.paired_loss(model(inputs[group]), y[group], mask[group])
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0, error_if_nonfinite=True)
            optimizer.step()
        model.eval()
        with torch.no_grad():
            losses.append(sequence.paired_loss(model(inputs), y, mask).item())
    return model, losses


def train(files, output, parent, device):
    x, y, mask, digest = training_data(files, device)
    output.mkdir(parents=True, exist_ok=False)
    info = dict(
        schema=sequence.SCHEMA,
        parent=hashlib.sha256(parent.read_bytes()).hexdigest(),
        source=digest,
        groups=len(x),
        games=int(mask.sum()),
        pairs=int((mask.sum(1) * (mask.sum(1) - 1) // 2).sum()),
        device=device,
    )
    runs = []
    for horizon in (0, 1, 2):
        for seed in (241240, 241241):
            model, losses = fit(x, y, mask, horizon, seed)
            path = output / f"sequence-{horizon}-{seed}.pt"
            torch.save(
                dict(**info, seed=seed, horizon=horizon, model=model.cpu().state_dict()), path
            )
            runs.append(
                dict(
                    horizon=horizon,
                    seed=seed,
                    file=path.name,
                    sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                    fit_loss=losses,
                )
            )
    info["runs"] = runs
    (output / "metrics.json").write_text(json.dumps(info, indent=2, allow_nan=False) + "\n")
    return info


def ensemble(directory, horizon, parent, device):
    meta = json.loads((directory / "metrics.json").read_bytes())
    if (
        meta["schema"] != sequence.SCHEMA
        or meta["parent"] != hashlib.sha256(parent.read_bytes()).hexdigest()
    ):
        raise ValueError("Unexpected spatial sequence checkpoint or parent")
    models = []
    for run in meta["runs"]:
        if run["horizon"] != horizon:
            continue
        path = directory / run["file"]
        if hashlib.sha256(path.read_bytes()).hexdigest() != run["sha256"]:
            raise ValueError("Changed spatial sequence weights")
        data = torch.load(path, map_location="cpu", weights_only=True)
        if any(data[k] != meta[k] for k in ("parent", "schema", "source")) or any(
            data[k] != run[k] for k in ("seed", "horizon")
        ):
            raise ValueError("Inconsistent sequence model metadata")
        m = sequence.SequenceRanker(horizon)
        m.load_state_dict(data["model"])
        models.append(m.eval().to(device))
    if len(models) != 2:
        raise ValueError("Expected two trained seeds")
    return models


@torch.no_grad()
def predict(models, features):
    if not models or len({m.horizon for m in models}) != 1:
        raise ValueError("Expected matching search horizons")
    width = sequence.WIDTHS[models[0].horizon]
    return torch.stack([model(features[..., :width]) for model in models]).mean(0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("features", type=Path)
    parser.add_argument("parent", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--device", default="cpu")
    args = parser.parse_args()
    files = sorted(args.features.glob("fit-*.npz"))
    info = train(files, args.output, args.parent, args.device)
    print(json.dumps(info, allow_nan=False))


if __name__ == "__main__":
    main()
