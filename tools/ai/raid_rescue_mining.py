"""Prioritize counterfactual searches after a completed defence has lost.

The scorer sees settled stock games, including the outcomes against other
attackers on this layout. Those fields must never reach live inference.
A target is a root with any independently verified rescue, counted once.
"""

import hashlib
from dataclasses import dataclass

import numpy as np


@dataclass(frozen=True)
class Opportunity:
    family: str
    key: str
    stars: int
    probability: float
    reply: int
    legal: int
    sibling_stars: tuple

    def features(self):
        if (
            not self.family
            or not self.key
            or type(self.stars) is not int
            or self.stars not in (1, 2, 3)
            or type(self.reply) is not int
            or self.reply < 1
            or type(self.legal) is not int
            or self.legal < 2
            or not 0 <= self.probability <= 1
            or any(type(y) is not int or y not in range(4) for y in self.sibling_stars)
        ):
            raise ValueError("Invalid completed defence opportunity")
        return [
            1.0,
            self.stars == 1,
            self.stars == 3,
            0 in self.sibling_stars,
            self.probability,
            self.reply <= 8,
            self.reply > 32,
            np.log2(self.legal) / 8,
        ]


def _validate(items):
    if len({item.key for item in items}) != len(items):
        raise ValueError("Repeated probe identifier")
    return np.array([item.features() for item in items], dtype=float)


@dataclass(frozen=True)
class Miner:
    weights: tuple
    training_families: frozenset

    @classmethod
    def fit(cls, observations):
        """Regularized logistic fit over distinct roots with the same probe budget."""
        items = [x for x, _ in observations]
        labels = [y for _, y in observations]
        if any(type(y) is not bool for y in labels) or len(set(labels)) != 2:
            raise ValueError("Expected verified rescue and non-rescue examples")
        x = _validate(items)
        y = np.array(labels, dtype=float)
        weights = np.zeros(x.shape[1])
        weights[0] = np.log(y.mean() / (1 - y.mean()))
        reg = np.eye(len(weights)) * 2.0
        reg[0, 0] = 0.0
        for _ in range(30):
            p = 1 / (1 + np.exp(-np.clip(x @ weights, -40, 40)))
            grad = x.T @ (p - y) + reg @ weights
            h = x.T @ ((p * (1 - p))[:, None] * x) + reg
            step = np.linalg.solve(h, grad)
            weights -= step
            if np.linalg.norm(step) < 1.0e-8:
                break
        if not np.isfinite(weights).all():
            raise ValueError("Nonfinite mining model")
        return cls(tuple(weights.tolist()), frozenset(x.family for x in items))

    def select(self, items, count, *, seed, random_control=False):
        """Choose at most one opportunity per layout, independent of input order."""
        if type(count) is not int or count < 0:
            raise ValueError("Invalid mining budget")
        if not items or not count:
            return []
        x = _validate(items)
        if self.training_families.intersection(item.family for item in items):
            raise ValueError("Reused training layout in mining evaluation")
        score = x @ np.asarray(self.weights)

        def tie(tag):
            return hashlib.sha256(f"{seed}/{tag}".encode()).digest()

        def order(i):
            item = items[i]
            return (tie(item.family) if random_control else -score[i], tie(item.key), item.key)

        selected = []
        seen = set()
        for i in sorted(range(len(items)), key=order):
            item = items[i]
            if item.family in seen:
                continue
            seen.add(item.family)
            selected.append(item.key)
            if len(selected) == count:
                break
        return selected
