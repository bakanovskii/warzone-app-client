"""Export the frozen attack 707 policy and value as little-endian Rust weights.

Accept the training checkpoint or its PhaseAttack subset. The laboratory's
attack_value_only flag suppresses priors in its wire protocol, but the trained
policy is still present. No optimizer, player data or Python runtime is shipped.
"""

import argparse
import hashlib
import io
import struct
from pathlib import Path

TRAINING = "3a24a1a615fc8988d413bd306b4dbfa93ae2b2c3175559001d0badf0545e4246"
PHASE = "09d68959de9238f0c08c4a271afb7e21683a76986bc31090fc18a671187e8df6"
ROOT = Path(__file__).resolve().parents[2]
DESTINATION = ROOT / "server/models/attack-spatial-707/weights.bin"


def export(src):
    raw = src.read_bytes()
    source = hashlib.sha256(raw).hexdigest()
    if source not in (TRAINING, PHASE):
        raise ValueError("Expected a pinned checkpoint for attack 707")
    import torch

    checkpoint = torch.load(io.BytesIO(raw), map_location="cpu", weights_only=True)
    state = checkpoint.pop("model")
    if source == TRAINING:
        if (
            checkpoint["schema"] != "pvp-conditional-28"
            or checkpoint["epoch"] != 707
            or checkpoint["balance_orders"] is not True
        ):
            raise ValueError("Unexpected attack training metadata")
        # These auxiliary heads run after policy and value on the shared embedding.
        aux = ("continuation.", "preference.", "outcomes.")
        state = {k: t for k, t in state.items() if not k.startswith(aux)}
    elif checkpoint != dict(
        schema="raid-attack-phase-v1",
        value_trained=True,
        attack_value_only=True,
        balance_orders=True,
    ):
        raise ValueError("Unexpected attack 707 metadata")
    out = bytearray(b"SPAT707\x01")

    def tensor(key, shape, axes=None):
        value = state.pop(key)
        if (
            tuple(value.shape) != shape
            or value.dtype != torch.float32
            or not torch.isfinite(value).all()
        ):
            raise ValueError(f"Invalid parameter {key}")
        if axes:
            value = value.permute(*axes)
        out.extend(struct.pack(f"<{value.numel()}f", *value.flatten().tolist()))

    def linear(name, inputs, outputs, *, bias=True):
        # Contiguous output channels let the native inner loop vectorize.
        tensor(name + ".weight", (outputs, inputs), (1, 0))
        if bias:
            tensor(name + ".bias", (outputs,))

    def norm(name):
        tensor(name + ".weight", (48,))
        tensor(name + ".bias", (48,))

    tensor("scales", (1, 4, 1, 1))
    for name, inputs, outputs in (("first", 7, 12), ("second", 12, 16)):
        tensor(name + ".weight", (outputs, inputs, 3, 3), (2, 3, 1, 0))
        tensor(name + ".bias", (outputs,))
    linear("world", 25, 48)
    linear("entity", 33, 48)
    for i in range(2):
        prefix = f"blocks.{i}."
        norm(prefix + "norm")
        linear(prefix + "qkv", 48, 144)
        linear(prefix + "merge", 48, 48)
        norm(prefix + "ff.0")
        linear(prefix + "ff.1", 48, 96)
        linear(prefix + "ff.3", 96, 48)
    norm("norm")
    linear("value.0", 48, 48)
    linear("value.2", 48, 4)
    tensor("kind.weight", (5, 8))
    linear("policy.0", 192, 64)
    linear("policy.2", 64, 1, bias=False)
    linear("rules", 6, 48, bias=False)
    linear("edge.0", 127, 48)
    linear("board.0", 153, 48)
    if state or len(out) != 8 + 4 * 72_240:
        raise ValueError("Unexpected attack 707 weight layout")
    return bytes(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("--out", type=Path, default=DESTINATION)
    args = parser.parse_args()
    data = export(args.checkpoint)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    if args.out.exists():
        if args.out.read_bytes() != data:
            raise ValueError("Destination already contains other weights")
    else:
        with args.out.open("xb") as f:
            f.write(data)
    print(hashlib.sha256(data).hexdigest(), args.out)


if __name__ == "__main__":
    main()
