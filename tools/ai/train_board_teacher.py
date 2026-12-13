#!/usr/bin/env python3
"""Train and serve a full-board PvP policy and value model for ai_arena."""

import argparse
import asyncio
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from time import perf_counter

import numpy as np
import torch
from run_self_play import digest, write_json
from torch import nn
from torch.nn import functional as F

SIZES = {"small": (56, 3, 2), "medium": (96, 4, 4), "large": (168, 7, 6)}
STRIDE = 4
ARRAYS = ("terrain", "units", "globals", "actions", "visits", "stars", "aux")


class Residual(nn.Module):
    def __init__(self, width):
        super().__init__()
        self.conv1 = nn.Conv2d(width, width, 3, padding=1)
        self.conv2 = nn.Conv2d(width, width, 3, padding=1)

    def forward(self, x, mask):
        return (x + 0.25 * self.conv2(self.conv1(x).relu() * mask)) * mask


class BoardTeacher(nn.Module):
    def __init__(self, size):
        super().__init__()
        width, blocks, attention = SIZES[size]
        self.stem = nn.Conv2d(8, width, STRIDE, stride=STRIDE)
        self.residual = nn.ModuleList(Residual(width) for _ in range(blocks))
        self.unit = nn.Linear(17, width)
        self.context = nn.Linear(9, width)
        layer = nn.TransformerEncoderLayer(
            width,
            4,
            dim_feedforward=width * 2,
            dropout=0,
            batch_first=True,
            norm_first=True,
        )
        self.attention = nn.TransformerEncoder(layer, attention, enable_nested_tensor=False)
        self.norm = nn.LayerNorm(width)
        self.value = nn.Sequential(nn.Linear(width, width), nn.GELU(), nn.Linear(width, 7))
        self.kind = nn.Embedding(5, width)
        self.destination = nn.Linear(6, width)
        self.policy = nn.Sequential(nn.Linear(width * 5, width), nn.GELU(), nn.Linear(width, 1))

    @staticmethod
    def at(grid, xy, valid):
        batch, width, height, columns = grid.shape
        x, y = xy.unbind(-1)
        ids = (y.clamp(0, height - 1) * columns + x.clamp(0, columns - 1)).long()
        features = (
            grid.flatten(2).transpose(1, 2).gather(1, ids.unsqueeze(-1).expand(batch, -1, width))
        )
        return features * valid.unsqueeze(-1)

    def forward(self, terrain, units, globals_, actions):
        batch, height, columns = terrain.shape
        valid = terrain != 3
        alive = units[..., 16] != 0
        unit_xy = units[..., :2].long()
        x, y = unit_xy.unbind(-1)
        on_board = alive & (x >= 0) & (x < columns) & (y >= 0) & (y < height)
        indices = y.clamp(0, height - 1) * columns + x.clamp(0, columns - 1)
        hp = units[..., 4:5]
        roles = torch.cat((units[..., 12:16] * hp, units[..., 6:7]), dim=-1)
        grid_units = units.new_zeros(batch, height * columns, 5)
        grid_units.scatter_add_(
            1, indices.unsqueeze(-1).expand(-1, -1, 5), roles * on_board.unsqueeze(-1)
        )
        tile_planes = (F.one_hot(terrain.long().clamp_max(2), 3) * valid.unsqueeze(-1)).float()
        tiles = torch.cat((tile_planes, grid_units.view(batch, height, columns, 5)), dim=-1)
        mask = F.max_pool2d(valid.unsqueeze(1).float(), STRIDE)
        board = self.stem(tiles.permute(0, 3, 1, 2)).relu() * mask
        for layer in self.residual:
            board = layer(board, mask)
        pool = board.sum(dim=(2, 3)) / mask.sum(dim=(2, 3)).clamp_min(1)
        tokens = self.unit(torch.cat((units[..., :2] / 64, units[..., 2:]), dim=-1))
        tokens = tokens + self.at(board, unit_xy // STRIDE, on_board)
        context = self.context(globals_) + pool
        tokens = torch.cat((context.unsqueeze(1), tokens), dim=1)
        padding = torch.cat((torch.zeros_like(alive[:, :1]), ~alive), dim=1)
        tokens = self.norm(self.attention(tokens, src_key_padding_mask=padding))
        global_token = tokens[:, 0]
        outputs = self.value(global_token)
        kind, actor, target, ax, ay = actions.long().unbind(-1)
        legal = kind >= 0
        landing = torch.stack((ax, ay), dim=-1)
        has_landing = (ax >= 0) & (ay >= 0) & legal
        coordinates = torch.cat((torch.zeros_like(unit_xy[:, :1]), unit_xy), dim=1)
        origin = coordinates.gather(1, actor.unsqueeze(-1).expand(-1, -1, 2))
        landing_features = torch.cat(
            (
                landing / 64,
                (landing - origin) / 8,
                landing.remainder(STRIDE) / STRIDE,
            ),
            dim=-1,
        )
        destination = self.destination(landing_features) * has_landing.unsqueeze(-1)

        def gather(index):
            return tokens.gather(1, index.unsqueeze(-1).expand(-1, -1, tokens.size(-1)))

        features = torch.cat(
            (
                global_token.unsqueeze(1).expand(-1, actions.size(1), -1),
                gather(actor),
                gather(target),
                self.kind(kind.clamp_min(0)),
                self.at(board, landing // STRIDE, has_landing) + destination,
            ),
            dim=-1,
        )
        logits = self.policy(features).squeeze(-1).masked_fill(~legal, -1e9)
        return logits, outputs[:, :4], outputs[:, 4:].sigmoid()


def align(n):
    return (n + STRIDE - 1) // STRIDE * STRIDE


def pack(inputs):
    height, width = (align(max(s["shape"][d] for s in inputs)) for d in (0, 1))
    count = len(inputs)
    terrain = np.full((count, height, width), 3, dtype=np.uint8)
    units = np.zeros((count, max(1, max(len(s["units"]) for s in inputs)), 17), dtype=np.float32)
    actions = np.zeros((count, max(1, max(len(s["actions"]) for s in inputs)), 5), dtype=np.int16)
    actions[..., 0] = -1
    for i, sample in enumerate(inputs):
        h, w = sample["shape"]
        terrain[i, :h, :w] = (
            np.frombuffer(sample["terrain"].encode(), dtype=np.uint8) - 48
        ).reshape(h, w)
        if sample["units"]:
            units[i, : len(sample["units"])] = sample["units"]
        if sample["actions"]:
            actions[i, : len(sample["actions"])] = sample["actions"]
    return terrain, units, np.asarray([s["globals"] for s in inputs], dtype=np.float32), actions


def pack_training(rows):
    arrays = pack([r["input"] for r in rows])
    visits = np.zeros(arrays[-1].shape[:2], dtype=np.float32)
    for i, row in enumerate(rows):
        counts = row["visits"]
        if len(counts) != len(row["input"]["actions"]) or counts and not sum(counts):
            raise ValueError("Invalid policy target")
        if counts:
            visits[i, : len(counts)] = np.asarray(counts) / sum(counts)
    return (
        *arrays,
        visits,
        np.asarray([r["stars"] for r in rows]),
        np.asarray([r["aux"] for r in rows], dtype=np.float32),
    )


def export(args, snapshot_path, mode, limit=None):
    snapshot = json.loads(snapshot_path.read_text())
    root = snapshot_path.parent.parent
    run = json.loads((root / "run.json").read_text())
    sources = [root / path for path in snapshot["shards"]]
    if limit is not None:
        sources = sources[:limit]
    out = args.out / "features"
    out.mkdir(exist_ok=True, parents=True)

    inputs = (args.arena, args.pack / "scene.json", args.value, args.policy)
    export_hashes = ":".join(digest(path) for path in inputs)
    policy_budget = args.policy_budget if mode != "solved" else 0
    flag = "--board-teacher-policy" if policy_budget else "--board-teacher"
    if mode == "solved":
        flag = "--board-teacher-solved"

    def shard(source):
        dest = out / f"{mode}-{source.parent.name}.npz"
        signature = f"{export_hashes}:{run['seed']}:{digest(source)}"
        if policy_budget:
            signature += f":policy:{policy_budget}"
        if dest.exists():
            with np.load(dest) as cached:
                if "source_signature" in cached and cached["source_signature"].item() == signature:
                    return dest
        command = [
            args.arena,
            "--reanalyze",
            args.pack,
            str(run["seed"]),
            str(policy_budget or 1),
            args.value,
            args.policy,
            flag,
        ]
        rows = []
        with ExitStack() as stack:
            archive = stack.enter_context(
                subprocess.Popen(["zstd", "-qdc", source], stdout=subprocess.PIPE)
            )
            arena = stack.enter_context(
                subprocess.Popen(command, stdin=archive.stdout, stdout=subprocess.PIPE)
            )
            archive.stdout.close()
            for line in arena.stdout:
                game = json.loads(line)
                for position in game["positions"]:
                    rows.append(
                        {
                            **position,
                            "stars": position.get("solved_stars", game["stars"]),
                            "aux": game["aux"],
                        }
                    )
            if arena.wait() or archive.wait():
                raise RuntimeError(f"Native board export failed for {source}")
        temporary = dest.with_suffix(".tmp")
        with temporary.open("wb") as stream:
            data = (
                dict(zip(ARRAYS, pack_training(rows), strict=True))
                if rows
                else {"stars": np.empty(0)}
            )
            if policy_budget:
                data["changed_preference"] = np.asarray(
                    [np.argmax(row["visits"]) != row["recorded_preferred"] for row in rows],
                    dtype=bool,
                )
                if rows and "root_prior" in rows[0]:
                    log_prior = np.zeros(data["visits"].shape, dtype=np.float32)
                    for i, row in enumerate(rows):
                        prior = np.asarray(row["root_prior"], dtype=np.float32)
                        if len(prior) != len(row["visits"]) or not np.all(prior > 0):
                            raise ValueError("Invalid recorded root prior")
                        log_prior[i, : len(prior)] = np.log(prior)
                    data["log_root_prior"] = log_prior
            np.savez_compressed(stream, **data, source_signature=np.asarray(signature))
        temporary.replace(dest)
        return dest

    total = changed = 0
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for i, dest in enumerate(pool.map(shard, sources), 1):
            with np.load(dest) as data:
                total += len(data["stars"])
                if policy_budget:
                    changed += int(data["changed_preference"].sum())
            changes = f", {changed:,} changed first choices" if policy_budget else ""
            print(f"{mode} {i}/{len(sources)}  {total:,} positions{changes}", flush=True)
    return total


def load_batches(paths, size, order, shuffle, with_prior=False):
    paths = list(paths)
    if shuffle:
        paths = [paths[i] for i in torch.randperm(len(paths), generator=order)]
    for path in paths:
        with np.load(path) as arrays:
            count = len(arrays["stars"])
            if not count:
                continue
            keys = (*ARRAYS, "log_root_prior") if with_prior else ARRAYS
            data = [torch.from_numpy(arrays[k]) for k in keys]
        rows = torch.randperm(count, generator=order) if shuffle else torch.arange(count)
        for group in rows.split(size):
            yield tuple(array[group] for array in data)


def use_device(name):
    if name == "auto":
        name = "cuda" if torch.cuda.is_available() else "cpu"
    device = torch.device(name)
    if device.type == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA requested but unavailable")
    return device


def evaluate(model, paths, args, device, solved=False):
    total = 0
    sums = torch.zeros(10, device=device)
    model.eval()
    with torch.inference_mode():
        for batch in load_batches(paths, args.batch, None, False, args.residual_policy):
            terrain, units, globals_, actions, target, stars, aux, *prior = (
                x.to(device) for x in batch
            )
            policy, value, predicted_aux = model(terrain, units, globals_, actions)
            if prior:
                policy = policy + prior[0]
            selected = policy.argmax(dim=-1, keepdim=True)
            has_policy = target.sum(dim=-1) > 0
            hits = (
                target.gather(1, selected).squeeze(1) > 0
                if solved
                else selected.squeeze(1) == target.argmax(dim=-1)
            )
            sums += torch.stack(
                (
                    (hits & has_policy).sum(),
                    (value.argmax(dim=-1) == stars).sum(),
                    F.cross_entropy(value, stars, reduction="sum"),
                    (target * (target.clamp_min(1e-12).log() - policy.log_softmax(dim=-1))).sum(),
                    (predicted_aux - aux).abs().mean(dim=-1).sum(),
                    has_policy.sum(),
                    *((predicted_aux - aux).abs().sum(dim=0).unbind()),
                    ((predicted_aux[:, 0] - aux[:, 0]) ** 2).sum(),
                )
            )
            total += len(stars)
    hits, stars, stars_loss, policy_loss, aux_loss, policies, hq, honor, losses, brier = (
        sums.cpu().tolist()
    )
    metrics = {
        "positions": total,
        "policy_positions": int(policies),
        "policy_top1": hits / max(policies, 1),
        "policy_kl": policy_loss / max(policies, 1),
        "stars_accuracy": stars / max(total, 1),
        "stars_ce": stars_loss / max(total, 1),
        "aux_mae": aux_loss / max(total, 1),
    }
    if args.raid_outcomes:
        metrics.update(
            hq_survival_mae=hq / max(total, 1),
            hq_survival_brier=brier / max(total, 1),
            honor_mae=honor / max(total, 1),
            defender_losses_mae=losses / max(total, 1),
        )
    return metrics


def fit(args, solved):
    torch.manual_seed(args.seed)
    if args.device != "cpu":
        torch.backends.cudnn.benchmark = False
    device = use_device(args.device)
    torch.set_num_threads(args.threads)
    order = torch.Generator().manual_seed(args.seed)
    paths = sorted((args.out / "features").glob(f"{'solved' if solved else 'train'}-*.npz"))
    valid = paths if solved else sorted((args.out / "features").glob("valid-*.npz"))
    if not paths or not valid:
        raise ValueError("Prepare training and validation rows first")
    model = BoardTeacher(args.size).to(device)
    if args.initial_checkpoint:
        initial = torch.load(args.initial_checkpoint, map_location=device, weights_only=True)
        if initial["size"] != args.size:
            raise ValueError("Initial checkpoint width must match --size")
        model.load_state_dict(initial["weights"])
    if args.policy_only:
        model.requires_grad_(False)
        for layer in (model.kind, model.destination, model.policy):
            layer.requires_grad_(True)
    if args.residual_policy:
        nn.init.zeros_(model.policy[-1].weight)
        nn.init.zeros_(model.policy[-1].bias)
    parameters = [p for p in model.parameters() if p.requires_grad]
    optimizer = torch.optim.AdamW(parameters, lr=args.learning_rate)
    size = sum(p.numel() for p in model.parameters())
    print(f"{size:,} parameters  {device}  {len(paths)} batches of positions", flush=True)
    progress = []
    started = perf_counter()
    best_loss = float("inf")
    best_epoch = 0
    path = args.out / f"{args.size}{'-solved' if solved else ''}.pt"
    for epoch in range(1, args.epochs + 1):
        model.train()
        for batch in load_batches(paths, args.batch, order, True, args.residual_policy):
            terrain, units, globals_, actions, target, stars, aux, *prior = (
                x.to(device) for x in batch
            )
            optimizer.zero_grad(set_to_none=True)
            policy, value, predicted_aux = model(terrain, units, globals_, actions)
            if prior:
                policy = policy + prior[0]
            policy_loss = -(target * policy.log_softmax(dim=-1)).sum() / (
                target.sum(dim=-1).count_nonzero().clamp_min(1)
            )
            loss = policy_loss
            if not args.policy_only:
                loss = loss + F.cross_entropy(value, stars)
                if not solved:
                    loss = loss + 0.2 * F.smooth_l1_loss(predicted_aux, aux)
            if not torch.isfinite(loss):
                raise RuntimeError("Non-finite training loss")
            loss.backward()
            torch.nn.utils.clip_grad_norm_(parameters, 5.0, error_if_nonfinite=True)
            optimizer.step()
        metrics = evaluate(model, valid, args, device, solved)
        print(f"epoch {epoch}: {metrics}", flush=True)
        progress.append(metrics)
        score = metrics["stars_ce"] + metrics["policy_kl"]
        if args.raid_outcomes:
            score += metrics["hq_survival_brier"] + metrics["honor_mae"]
        if score < best_loss:
            best_loss = score
            best_epoch = epoch
            checkpoint = {"size": args.size, "weights": model.state_dict()}
            if args.raid_outcomes:
                checkpoint["aux_schema"] = "raid-v1"
            torch.save(checkpoint, path.with_suffix(".tmp"))
            path.with_suffix(".tmp").replace(path)
        if solved and metrics["policy_top1"] >= 0.995 and metrics["stars_accuracy"] >= 0.995:
            break
    corpus = args.out / "corpus.json"
    report = {
        "parameters": size,
        "size": args.size,
        "policy_only": args.policy_only,
        "residual_policy": args.residual_policy,
        "raid_outcomes": args.raid_outcomes,
        "trainable_parameters": sum(p.numel() for p in parameters),
        "batch": args.batch,
        "learning_rate": args.learning_rate,
        "threads": args.threads,
        "best_epoch": best_epoch,
        "corpus_sha256": digest(corpus) if corpus.is_file() else None,
        "initial_checkpoint_sha256": digest(args.initial_checkpoint)
        if args.initial_checkpoint
        else None,
        "device": str(device),
        "torch": torch.__version__,
        "seed": args.seed,
        "seconds": perf_counter() - started,
        "validation": progress,
        "checkpoint_sha256": digest(path),
    }
    write_json(path.with_suffix(".report.json"), report)
    if not solved:
        parent = json.loads(args.value.read_text())
        if corpus.is_file():
            parent["training_battles"] = json.loads(corpus.read_text()).get(
                "training_battles",
                parent["training_battles"],
            )
        parent.pop("ply_discount", None)
        parent.pop("finish_time", None)
        parent.pop("reply_threat", None)
        parent["board_teacher"] = path.name
        if args.residual_policy:
            parent["board_teacher_root_policy"] = True
            parent["board_teacher_policy_residual"] = True
        write_json(path.with_suffix(".json"), parent)


def load_teacher(checkpoint, device):
    saved = torch.load(checkpoint, map_location=device, weights_only=True)
    model = BoardTeacher(saved["size"]).to(device).eval()
    model.load_state_dict(saved["weights"])
    model.raid_outcomes = saved.get("aux_schema") == "raid-v1"
    return model


def load_predictor(checkpoint, device):
    torch.set_num_threads(1)
    model = load_teacher(checkpoint, device)

    @torch.inference_mode()
    def predict(samples):
        inputs = tuple(torch.from_numpy(x).to(device) for x in pack(samples))
        policy, value, auxiliary = model(*inputs)
        stars = value.softmax(dim=-1).cpu().tolist()
        priors = policy.softmax(dim=-1).cpu().tolist()
        results = [
            {"stars": w, "priors": p[: len(sample["actions"])]}
            for sample, w, p in zip(samples, stars, priors, strict=True)
        ]
        if model.raid_outcomes:
            for result, (hq, honor, _) in zip(results, auxiliary.cpu().tolist(), strict=True):
                result.update(honor=honor, headquarters_survival=hq)
        return results

    return predict


def worker(checkpoint):
    predict = load_predictor(
        checkpoint, use_device(os.environ.get("WARZONE_TEACHER_DEVICE", "cpu"))
    )
    print("ready", flush=True)
    for line in sys.stdin:
        request = json.loads(line)
        rows = predict(request if isinstance(request, list) else [request])
        print(
            json.dumps(rows if isinstance(request, list) else rows[0], allow_nan=False), flush=True
        )


async def broker(args):
    os.umask(0o077)
    checkpoints = [path.resolve() for path in (args.checkpoint, *args.also_checkpoint)]
    if len(set(checkpoints)) != len(checkpoints):
        raise ValueError("Board teacher checkpoints must be distinct")
    device = use_device(args.device)
    predictors = {path: load_predictor(path, device) for path in checkpoints}
    queues = {path: asyncio.Queue() for path in checkpoints}

    async def serve(reader, writer):
        try:
            checkpoint = Path(json.loads(await reader.readline()))
            if checkpoint not in queues:
                writer.write(b"wrong checkpoint\n")
                await writer.drain()
                return
            queue = queues[checkpoint]
            writer.write(b"ready\n")
            await writer.drain()
            while line := await reader.readline():
                result = asyncio.get_running_loop().create_future()
                queue.put_nowait((json.loads(line), result))
                writer.write(json.dumps(await result, allow_nan=False).encode() + b"\n")
                await writer.drain()
        except (ConnectionError, asyncio.CancelledError):
            pass
        finally:
            writer.close()

    async def batch(checkpoint, predict, queue):
        count = batches = max_size = 0
        started = perf_counter()
        last = started
        while True:
            group = [await queue.get()]
            if queue.qsize() < args.batch - 1 and args.batch > 1:
                await asyncio.sleep(args.wait_ms / 1000)
            while len(group) < args.batch and not queue.empty():
                group.append(queue.get_nowait())
            try:
                output = predict([sample for sample, _ in group])
            except Exception as error:
                for _, result in group:
                    if not result.done():
                        result.set_exception(error)
                raise
            for (_, result), row in zip(group, output, strict=True):
                if not result.done():
                    result.set_result(row)
            count += len(group)
            batches += 1
            max_size = max(max_size, len(group))
            now = perf_counter()
            if now - last >= 20:
                print(
                    f"{checkpoint.name}: {count:,} requests, {count / (now - started):.1f}/s, "
                    f"batch mean {count / batches:.1f}, max {max_size}",
                    flush=True,
                )
                last = now

    server = await asyncio.start_unix_server(serve, path=args.socket, limit=8 * 1024 * 1024)
    print("ready", flush=True)
    try:
        async with server:
            await asyncio.gather(
                *(batch(path, predictors[path], queues[path]) for path in checkpoints)
            )
    finally:
        args.socket.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "mode", choices=("prepare", "fit", "solved", "evaluate", "worker", "broker")
    )
    parser.add_argument("checkpoint", nargs="?", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--initial-checkpoint", type=Path)
    parser.add_argument("--policy-only", action="store_true", help="Update the policy head only")
    parser.add_argument(
        "--raid-outcomes",
        action="store_true",
        help="Use headquarters, honor and defender losses as the outcome targets",
    )
    parser.add_argument(
        "--residual-policy", action="store_true", help="Learn a root-prior correction"
    )
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    for name in ("value", "policy", "train-snapshot", "valid-snapshot"):
        parser.add_argument(f"--{name}", type=Path)
    parser.add_argument("--solved-shards", type=int, default=5)
    parser.add_argument("--policy-budget", type=int, default=0, help="Recompute policy targets")
    parser.add_argument("--size", choices=SIZES, default="medium")
    parser.add_argument("--device", default="auto")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--threads", type=int, default=4)
    parser.add_argument("--batch", type=int, default=96)
    parser.add_argument("--socket", type=Path)
    parser.add_argument("--also-checkpoint", type=Path, action="append", default=[])
    parser.add_argument("--wait-ms", type=float, default=1.0)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--seed", type=int, default=41202101)
    parser.add_argument("--learning-rate", type=float, default=0.0005)
    args = parser.parse_args()
    if args.policy_only and (args.mode != "fit" or args.initial_checkpoint is None):
        parser.error("--policy-only needs fit and an initial checkpoint")
    if args.raid_outcomes and (args.mode not in ("fit", "evaluate") or args.policy_only):
        parser.error("--raid-outcomes needs joint training or evaluation")
    if args.residual_policy and args.mode != "evaluate" and not args.policy_only:
        parser.error("--residual-policy needs a policy-only fit or evaluation")
    if args.policy_budget < 0 or args.policy_budget and args.mode != "prepare":
        parser.error("--policy-budget applies to data preparation")
    if args.also_checkpoint and args.mode != "broker":
        parser.error("--also-checkpoint applies to the inference broker")
    if args.mode in ("evaluate", "worker", "broker") and args.checkpoint is None:
        parser.error("Provide the board teacher checkpoint")
    if args.mode in ("prepare", "fit", "solved", "evaluate") and args.out is None:
        parser.error("Provide the output directory with --out")
    if args.mode == "prepare" and not all(
        (args.train_snapshot, args.valid_snapshot, args.value, args.policy)
    ):
        parser.error("Provide both snapshots, the value model and the policy model")
    if args.mode == "fit" and args.value is None:
        parser.error("Provide the compatible PvP model with --value")
    if (
        args.mode in ("fit", "solved")
        and min(args.epochs, args.batch, args.threads, args.learning_rate) <= 0
    ):
        parser.error("Use positive training settings")
    if args.mode == "worker":
        worker(args.checkpoint)
    elif args.mode == "broker":
        if args.socket is None or args.socket.exists() or args.batch < 1 or args.wait_ms < 0:
            parser.error("Use a new socket, a positive batch size and a nonnegative wait")
        try:
            asyncio.run(broker(args))
        except KeyboardInterrupt:
            pass
    elif args.mode == "prepare":
        counts = {
            "solved": export(args, args.train_snapshot, "solved", args.solved_shards),
            "valid": export(args, args.valid_snapshot, "valid"),
            "train": export(args, args.train_snapshot, "train"),
        }
        write_json(
            args.out / "corpus.json",
            {
                **counts,
                "policy_budget": args.policy_budget or None,
                "training_battles": json.loads(args.train_snapshot.read_text())["battles"],
                "sha256": {
                    str(p): digest(p)
                    for p in (
                        args.arena,
                        args.pack / "scene.json",
                        args.train_snapshot,
                        args.valid_snapshot,
                        args.value,
                        args.policy,
                    )
                },
            },
        )
    elif args.mode == "evaluate":
        if min(args.batch, args.threads) < 1:
            parser.error("Use positive batch and thread counts")
        paths = sorted((args.out / "features").glob("valid-*.npz"))
        if not paths:
            parser.error("Prepare validation rows first")
        device = use_device(args.device)
        torch.set_num_threads(args.threads)
        print(json.dumps(evaluate(load_teacher(args.checkpoint, device), paths, args, device)))
    else:
        fit(args, args.mode == "solved")


if __name__ == "__main__":
    main()
