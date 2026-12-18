"""Incremental, native-compatible defence learning, independent of arena promotion.

Replay shards hold only the current training split. Their fingerprints bind the
ordered replay history on restart. The evaluator is read-only and has no path
back to the learner. Raw search targets can be compared with the sensitivity
test that discounts one visit per action (the archive has no seed masks).
"""

import hashlib
import json
import math
from collections import Counter
from copy import deepcopy
from dataclasses import dataclass

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from . import train_raid_full_policy as policy
    from . import train_raid_line_value as value
else:
    import train_raid_full_policy as policy
    import train_raid_line_value as value


def visit_target(visits, discount):
    counts = np.asarray(visits)
    if (
        not isinstance(discount, bool)
        or not np.issubdtype(counts.dtype, np.integer)
        or counts.ndim != 1
        or counts.size < 2
        or not np.isfinite(counts).all()
        or counts.min() < 0
        or counts.sum() <= 0
    ):
        raise ValueError("Invalid search counts")
    counts = counts.astype(np.float64)
    if discount:
        adjusted = np.maximum(0, counts - 1)
        if adjusted.sum() > 0:
            counts = adjusted
    return counts / counts.sum()


def balanced(families):
    n = Counter(families)
    if not n or any(not isinstance(f, str) or not f.strip() for f in n):
        raise ValueError("Expected labelled families")
    return np.array([1 / n[f] / len(n) for f in families])


PRIORITY = {"rescue": 0.4, "hold": 0.4, "stars": 0.2}


def verified_targets(roots, kinds, allowed, device, *, latest=(), recent=0.0):
    """Conditional targets over *verified* actions, never over untested alternatives.

    Counts are relative outcome weights supplied by the collector, not visits.
    No forced-visit discount or unvisited sampling correction applies here.
    """
    if not 0 <= recent <= 1 or not set(latest) <= allowed:
        raise ValueError("Invalid recent verified families")
    grouped = {kind: [] for kind in PRIORITY}
    for row, kind in zip(roots, kinds, strict=True):
        if (
            kind not in grouped
            or row[0] not in allowed
            or len(row) != 4
            or row[3] != 1
            or np.any(np.asarray(row[2]) <= 0)
        ):
            raise ValueError("Invalid verified menu")
        grouped[kind].append(row)
    records, weights = [], []
    for kind, group in grouped.items():
        if not group:
            continue
        batch, mass = policy.search_records(group)
        # Within each class retain equal weight per family. Reserve the same
        # fresh fraction as the value comparisons, even for multi-root maps.
        fresh = np.array([row[0] in latest for row in group])
        if recent and fresh.any():
            subset = fresh * mass
            mass = (1 - recent) * np.asarray(mass) + recent * subset / subset.sum()
        elif recent == 1:
            continue
        records.extend(batch)
        weights.extend(PRIORITY[kind] * w for w in mass)
    if not records:
        raise ValueError("Missing verified menus")
    w = torch.tensor(weights, device=device, dtype=torch.float32)
    return policy._search_batch(records, device), w / w.sum()


@dataclass
class Shard:
    digest: str
    groups: set
    roots: list
    root_mass: np.ndarray
    positions: np.ndarray
    outcomes: np.ndarray
    position_mass: np.ndarray
    pairs: dict
    discount: bool
    pair_counts: dict

    @staticmethod
    def _batches(labels, groups):
        pairs = {}
        for key, rows in labels.items():
            if key not in {k + s for k in ("policy", "value") for s in ("", "_hold", "_stars")}:
                raise ValueError("Unexpected comparison type")
            if not rows:
                continue
            if not {r[0] for r in rows} <= groups:
                raise ValueError("Label outside replay shard")
            t, mass = (
                policy.batch(rows, "cpu")
                if key.startswith("policy")
                else value.contrast_batch(rows, groups, "cpu")
            )
            pairs[key] = t, mass
        counts = {key: len({row[0] for row in labels[key]}) for key in pairs}
        return pairs, counts

    @classmethod
    def comparisons(cls, digest, labels):
        """Replayed forks may teach preferences, never unforced outcome frequencies."""
        groups = {r[0] for batch in labels.values() for r in batch}
        if not digest or not groups:
            raise ValueError("Missing contrast-only data")
        pairs, counts = cls._batches(labels, groups)
        return cls(
            digest,
            groups,
            [],
            np.empty(0),
            np.empty((0, 135), np.float32),
            np.empty(0, np.int64),
            np.empty(0),
            pairs,
            False,
            counts,
        )

    @classmethod
    def load(cls, digest, data, discount=True):
        if not isinstance(discount, bool):
            raise ValueError("Invalid visit discount")
        roots, root_mass = policy.search_records(data["roots"])
        if discount:
            roots = [
                (x, visit_target(raw[2], True), c)
                for (x, _, c), raw in zip(roots, data["roots"], strict=True)
            ]
        positions = data["positions"]
        lengths = [len(g) for g in positions]
        payouts = np.asarray(data["payouts"])
        if (
            not roots
            or not lengths
            or not min(lengths)
            or not digest
            or len(lengths) != len(data["families"])
            or payouts.shape != (len(lengths),)
            or not np.issubdtype(payouts.dtype, np.integer)
            or payouts.min() < 0
            or payouts.max() > 3
        ):
            raise ValueError("Missing searches or settled trajectories")
        weights = balanced(data["families"])
        x = np.concatenate(positions).astype(np.float32, copy=False)
        y = np.repeat(payouts.astype(np.int64), lengths)
        if x.shape != (len(y), 135) or not np.isfinite(x).all():
            raise ValueError("Bad value observations")
        groups = set(data["families"]) | {r[0] for r in data["roots"]}
        pairs, counts = cls._batches(data["labels"], groups)
        return cls(
            digest,
            groups,
            roots,
            np.asarray(root_mass),
            x,
            y,
            np.repeat(weights / lengths, lengths),
            pairs,
            discount,
            counts,
        )


class Replay:
    """Balance each family and each target separately, reserving mass for fresh games."""

    def __init__(self, excluded=()):
        self.used = set(excluded)
        self.shards = []

    def append(self, shard):
        if self.used & shard.groups or shard.digest in self.history:
            raise ValueError("Repeated or reserved replay data")
        self.used.update(shard.groups)
        self.shards.append(shard)

    @property
    def history(self):
        return [s.digest for s in self.shards]

    def distribution(self, recent, *, key=None):
        """Weight each objective by the families that actually supply it."""
        if not self.shards or not 0 <= recent <= 1:
            raise ValueError("Expected replay shards and a valid recent fraction")
        p = np.array(
            [len(s.groups) if s.roots else 0 for s in self.shards]
            if key is None
            else [s.pair_counts.get(key, 0) for s in self.shards],
            dtype=np.float64,
        )
        eligible = np.flatnonzero(p)
        if not len(eligible):
            if key is None:
                raise ValueError("No unforced games for calibration")
            return p
        # The newest *unforced* batch stays recent even if new forks follow it.
        # Missing labels in the newest shard should not create a new event.
        latest = eligible[-1] if key is None else len(p) - 1
        if key is not None and not p[latest]:
            return p / p.sum() if recent < 1 else np.zeros_like(p)
        p *= (1 - recent) / p.sum()
        p[latest] += recent
        return p

    def draw(self, rng, n, recent, search):
        items = []
        for shard, count in zip(
            self.shards, rng.multinomial(n, self.distribution(recent)), strict=True
        ):
            if not count:
                continue
            w = shard.root_mass if search else shard.position_mass
            indices = rng.choice(len(w), size=count, p=w / w.sum())
            if search:
                items.extend(shard.roots[i] for i in indices)
            else:
                items.append((shard.positions[indices], shard.outcomes[indices]))
        if search:
            return items
        return tuple(np.concatenate(a) for a in zip(*items, strict=True))

    def contrasts(self, key, device, recent):
        # Each rare event has its own objective. A shard with no events of
        # this type cannot consume the gradient allocated to that objective.
        available = [
            (s, w)
            for s, w in zip(self.shards, self.distribution(recent, key=key), strict=True)
            if key in s.pairs and w > 0
        ]
        if not available:
            return None
        x = torch.cat([s.pairs[key][0] for s, _ in available]).to(device)
        m = torch.cat([s.pairs[key][1] * w for s, w in available]).to(device)
        return x, m / m.sum()


class Learner:
    """The latest finite weights and Adam moments continue even after a lost match."""

    def __init__(self, base_policy, base_value, device, seed):
        self.base = (base_policy, base_value)
        self.base_digest = hashlib.sha256(
            json.dumps(self.base, sort_keys=True, allow_nan=False).encode()
        ).hexdigest()
        self.device = device
        self.policy = policy.Head(base_policy, 1).to(device)
        self.anchor = deepcopy(self.policy).requires_grad_(False)
        self.value = value.Head(value.training_head(base_value, True), 4).to(device)
        self.optimizer = torch.optim.Adam(
            [
                {"params": self.policy.parameters(), "lr": 0.00028},
                {"params": self.value.parameters(), "lr": 0.00035},
            ]
        )
        self.rng = np.random.default_rng(seed)
        self.steps = 0

    def state(self, replay):
        return dict(
            base=self.base_digest,
            discounts=[s.discount for s in replay.shards],
            steps=self.steps,
            history=replay.history,
            rng=self.rng.bit_generator.state,
            policy=self.policy.state_dict(),
            value=self.value.state_dict(),
            optimizer=self.optimizer.state_dict(),
        )

    def restore(self, state, replay):
        if (
            self.base_digest != state["base"]
            or replay.history != state["history"]
            or state["discounts"] != [s.discount for s in replay.shards]
        ):
            raise ValueError("The anchor or replay history changed")
        self.policy.load_state_dict(state["policy"])
        self.value.load_state_dict(state["value"])
        self.optimizer.load_state_dict(state["optimizer"])
        self.rng.bit_generator.state = state["rng"]
        self.steps = state["steps"]

    def export(self):
        p, v = deepcopy(self.base)
        self.policy.export(p)
        head = value.training_head(v, True)
        self.value.export(head)
        v["pvp_objective_head"] = head
        return p, v

    def update(
        self,
        replay,
        *,
        steps,
        recent=0.25,
        imitation=0.12,
        contrast=1.0,
        anchor_weight=0.25,
        verified=None,
        verified_recent=None,
    ):
        """Replace policy pairs with verified conditional menus when supplied."""
        if (
            type(steps) is not int
            or steps < 1
            or not replay.shards
            or not 0 <= recent <= 1
            or (verified_recent is not None and not 0 <= verified_recent <= 1)
            or not all(math.isfinite(x) and x >= 0 for x in (imitation, contrast, anchor_weight))
        ):
            raise ValueError("Invalid update")
        device = self.device
        if verified is not None:
            allowed = set().union(*(s.groups for s in replay.shards))
            menus, menu_mass = verified_targets(
                verified["roots"],
                verified["kinds"],
                allowed,
                device,
                latest=replay.shards[-1].groups,
                recent=recent if verified_recent is None else verified_recent,
            )
        metrics = []
        terms = []
        for kind_name, priority in PRIORITY.items():
            suffix = "" if kind_name == "rescue" else "_" + kind_name
            for kind in ("policy", "value"):
                if kind == "policy" and verified is not None:
                    continue
                batch = replay.contrasts(kind + suffix, device, recent)
                if batch is None:
                    continue
                x, mass = batch
                with torch.no_grad():
                    margin = self.margin(kind, x)
                    floor = 1.0 if kind == "policy" else 0.01
                    scale = (mass @ margin.abs()).clamp_min(floor)
                terms.append((kind, x, mass, scale, priority))
        for _ in range(steps):
            batch = policy._search_batch(replay.draw(self.rng, 64, recent, True), device)
            x, y = replay.draw(self.rng, 256, recent, False)
            win, stars = value.losses(
                self.value(torch.as_tensor(x, device=device)), torch.as_tensor(y, device=device)
            )
            ce, kl = policy._search_errors(
                self.policy, batch, policy._log_policy(self.anchor, batch)
            )
            calibration = (win + 0.25 * stars).mean()
            loss = calibration + imitation * ce.mean() + anchor_weight * kl.mean()
            if verified is not None:
                logp = policy._log_policy(self.policy, menus)
                loss = loss - contrast * (menu_mass @ (logp * menus[:, :, 105]).sum(-1))
            for kind, t, mass, scale, priority in terms:
                margin = self.margin(kind, t)
                penalty = mass @ F.softplus(-margin / scale)
                loss = loss + contrast * priority * penalty
            self.optimizer.zero_grad(set_to_none=True)
            loss.backward()
            for net in (self.policy, self.value):
                torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
            self.optimizer.step()
            self.steps += 1
            metrics.append(torch.stack([loss, calibration, ce.mean(), kl.mean()]).detach())
        summary = torch.stack(metrics).mean(0)
        if not torch.isfinite(summary).all():
            raise ValueError("Nonfinite training result")
        return dict(
            zip(("loss", "calibration", "search_ce", "anchor_kl"), summary.tolist(), strict=True)
        )

    def margin(self, kind, x):
        if kind == "policy":
            z = self.policy(x).squeeze(-1)
            return z[:, 0] - z[:, 1]
        return value.honor_margin(self.value(x), x)
