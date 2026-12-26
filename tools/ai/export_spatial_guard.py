"""Export the frozen GNN defence policy as native, input-major weights.

Usage: python -m tools.ai.export_spatial_guard gnn-7-1701.pt policy.json
"""

import argparse
import hashlib
import json
from pathlib import Path

import torch

if __package__:
    from . import raid_spatial
else:
    import raid_spatial

SOURCE = "bd1cc5c0ea036767c980f2170b15258ea1f9a5148cd7208c5a2c01f928be375e"


def export(path):
    if hashlib.sha256(path.read_bytes()).hexdigest() != SOURCE:
        raise ValueError("Unexpected spatial defence checkpoint")
    checkpoint = torch.load(path, map_location="cpu", weights_only=True)
    spec = dict(schema=1, arch="gnn", heads=7, seed=1701)
    if any(checkpoint[k] != value for k, value in spec.items()):
        raise ValueError("Expected a seven-head GNN")
    model = raid_spatial.Spatial("gnn")
    params = checkpoint["model"]
    for name in ("edge", "corner"):
        if not torch.equal(params["encoder." + name], getattr(model.encoder, name)):
            raise ValueError("Grid adjacency differs from the native graph")
    model.load_state_dict(params)

    def layer(key):
        weights = params[key + ".weight"]
        if weights.ndim == 2:
            weights = weights.t()
        return dict(w=weights.flatten().tolist(), b=params[key + ".bias"].tolist())

    def step(index):
        name = f"encoder.steps.{index}."
        return dict(norm=layer(name + "0"), first=layer(name + "1"), second=layer(name + "3"))

    # The outcome and attrition heads do not contribute to move priors.
    return dict(
        format="warzone-siege-grid-gnn-v1",
        project=layer("project"),
        steps=[step(0), step(1)],
        norm=layer("norm"),
        context=layer("context.0"),
        unit=layer("unit.0"),
        kind=params["kind.weight"].tolist(),
        score=layer("score.0"),
        output=layer("score.2"),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    torch.set_num_threads(1)
    out = json.dumps(export(args.checkpoint), allow_nan=False, separators=(",", ":")) + "\n"
    args.output.write_text(out, encoding="utf-8")
    print(hashlib.sha256(out.encode()).hexdigest())


if __name__ == "__main__":
    main()
