"""Fit an attack target residual on a single pass of a frozen v2 model."""

import argparse
import json
import random
import time
from pathlib import Path

import torch
from torch.nn.utils.rnn import pad_sequence

if __package__:
    from . import raid_attack_cache as cache
    from . import train_raid_attack_motion as motion
else:
    import raid_attack_cache as cache
    import train_raid_attack_motion as motion

net = motion.net
volley = net.volley
base = motion.base


@torch.no_grad()
def extract(model, rows, device, batch=24):
    """Keep only legal targets, summed search visits and executed Shot IDs."""
    if not model.hierarchical or model.volley is not None:
        raise ValueError("Expected a v2 spatial attack model")
    records = []
    for items in base.buckets(rows, batch):
        x, p, _ = base.collate(items, device)
        out, state, units = model.score_board(x)
        feat, prior, valid = volley.inputs(x, state, units, out["policy"])
        kind, _, target = x["command"][..., :3].unbind(-1)
        shot = (kind == 3) & x["legal"]
        labels = volley.aggregate(p, target, shot, prior.shape[1])
        ids = torch.arange(len(items), device=device)
        chosen = torch.tensor(
            [z["chosen"] if z["chosen"] is not None else -1 for z, _, _ in items], device=device
        )
        executed = torch.zeros_like(prior)
        sel = chosen.clamp_min(0)
        executed[ids, target[ids, sel]] = (shot[ids, sel] & (chosen >= 0)).float()
        values = torch.cat([feat, torch.stack([prior, labels, executed, valid.float()], -1)], -1)
        packed = values[valid].cpu()
        records.extend(packed.split(valid.sum(1).tolist()))
    return records


def pack(records, size, device, *, training):
    # A single-target menu has no gradient. Keep it when reporting accuracy.
    if training:
        records = [r for r in records if len(r) > 1 and r[:, -3].sum().item() > 0]
    else:
        records = [r for r in records if len(r)]
    if not records:
        raise ValueError("No usable stationary targets")
    records.sort(key=len)
    return [
        pad_sequence(records[i : i + size], batch_first=True).to(device)
        for i in range(0, len(records), size)
    ]


def prediction(head, data):
    prior, labels, executed, mask = data[..., -4:].unbind(-1)
    valid = mask.bool()
    if head is None:
        scores = prior.masked_fill(~valid, torch.finfo(prior.dtype).min)
    else:
        scores = head.scores(data[..., :-4], prior, valid)
    ce = -(labels * scores.log_softmax(1)).sum(1)
    return scores, labels, executed, ce


@torch.no_grad()
def evaluate(head, batches):
    stats = batches[0].new_zeros(7)
    for data in batches:
        scores, labels, executed, ce = prediction(head, data)
        top = scores.argmax(1, keepdim=True)
        hits = executed.gather(1, top).squeeze(1)
        choice = data[..., -1].sum(1) > 1
        stats += torch.stack(
            [
                ce.sum(),
                labels.sum(),
                hits.sum(),
                executed.sum(),
                (hits * choice).sum(),
                (executed.sum(1) * choice).sum(),
                (choice & (labels.sum(1) > 0)).sum(),
            ]
        )
    loss, weight, correct, total, multi, decisions, supervised = stats.tolist()
    return dict(
        ce=loss / weight if weight else None,
        weight=weight,
        correct=int(correct),
        total=int(total),
        multi_correct=int(multi),
        multi_total=int(decisions),
        supervised=int(supervised),
    )


def epoch(head, opt, batches):
    for data in batches:
        _, labels, _, ce = prediction(head, data)
        loss = ce.sum() / labels.sum().clamp_min(1e-8)
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(head.parameters(), 1.0, error_if_nonfinite=True)
        opt.step()


def train(args):
    device = args.device
    torch.set_num_threads(1)
    if device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.35)

    start = time.monotonic()

    def now():
        if device == "cuda":
            torch.cuda.synchronize()
        return time.monotonic() - start

    args.output.mkdir(parents=True, exist_ok=False)
    parent = net.load(args.checkpoint, device).requires_grad_(False)
    train_rows, held, counts = cache.cached_dataset(
        args.boards, args.labels, args.games, args.cache
    )
    prep = now()
    records = extract(parent, train_rows, device)
    train_b = pack(records, args.batch, device, training=True)
    mid = now()
    tests = {
        k: pack(extract(parent, v, device), args.batch, device, training=False)
        for k, v in held.items()
    }
    encoded = now()
    metadata = dict(
        schema=volley.SCHEMA,
        seed=args.seed,
        epochs=args.epochs,
        batch=args.batch,
        parent=motion.digest(args.checkpoint),
        **counts,
        training_rows=len(train_rows),
        training_decisions=sum(len(b) for b in train_b),
        held={k: len(v) for k, v in held.items()},
    )
    report = dict(
        **metadata,
        device=device,
        timing=dict(load=prep, encode_train=mid - prep, encode_test=encoded - mid),
        v2={k: evaluate(None, b) for k, b in tests.items()},
    )
    print(json.dumps(report, allow_nan=False), flush=True)
    # Collect timing before computing source digests and writing checkpoints.
    for control in (False, True):
        name = "no_hints" if control else "volley"
        torch.manual_seed(args.seed)
        order = random.Random(args.seed)
        head = volley.VolleyHead(net.WIDTH).to(device)
        opt = torch.optim.AdamW(head.parameters(), lr=0.002)
        if control:
            # Remove hints in both training and evaluation. On export the
            # corresponding first-layer weights must also be identically zero.
            for b in train_b + [z for group in tests.values() for z in group]:
                b[..., -4 - volley.HINTS : -4] = 0
        batches = train_b.copy()
        log = []
        for i in range(1, args.epochs + 1):
            order.shuffle(batches)
            begin = now()
            epoch(head, opt, batches)
            trained = now()
            scores = {k: evaluate(head, b) for k, b in tests.items()}
            row = dict(epoch=i, train_s=trained - begin, eval_s=now() - trained, **scores)
            log.append(row)
        if control:
            with torch.no_grad():
                head.net[0].weight[:, -volley.HINTS :] = 0
        weights = {k: v.cpu() for k, v in parent.state_dict().items()}
        weights.update({"volley." + k: v.detach().cpu() for k, v in head.state_dict().items()})
        torch.save(dict(**metadata, model=weights, hints=not control), args.output / f"{name}.pt")
        report[name] = log
        print(name, json.dumps(log[-1], allow_nan=False), flush=True)
    report["timing"]["elapsed"] = now()
    if device == "cuda":
        report["peak_mib"] = torch.cuda.max_memory_allocated() // 2**20
    report["dataset_sha256"] = motion.digest(args.cache / "dataset.bin")
    (args.output / "metrics.json").write_text(json.dumps(report, indent=2, allow_nan=False))
    print(report["timing"], flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("boards", "labels", "games", "checkpoint", "cache", "output"):
        parser.add_argument(key, type=Path)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--epochs", type=int, default=8)
    parser.add_argument("--seed", type=int, default=241231)
    parser.add_argument("--batch", type=int, default=128)
    args = parser.parse_args()
    if args.epochs < 1 or args.batch < 1:
        parser.error("Expected positive batch and epoch counts")
    train(args)


if __name__ == "__main__":
    main()
