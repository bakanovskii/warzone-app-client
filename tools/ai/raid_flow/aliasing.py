"""Audit indistinguishable actions on each recorded policy menu independently."""

import math
from collections import defaultdict

from .store import require


class MenuAliases:
    """Bounds for raw top choices and a KL lower bound for the sampled objective.

    The same logit is used for every member of a feature group. In the learner
    each visited member contributes exp(logit) to the normalizer, and each
    sampled zero contributes exp(logit) / inclusion. The gradient already
    pools the group's visits. Collapsing rows without preserving multiplicity
    would change the target seen by all the other actions.
    """

    def __init__(self):
        self.menus = self.repeated = self.ambiguous = self.ambiguous_leaders = 0
        self.mixed_zero = 0
        self.visit_floor = self.corrected_floor = 0.0
        self.bounds = dict(before_min=0, before_max=0, after_min=0, after_max=0)

    def add(self, inputs, visits, inclusion, before, after):
        """Use raw argmax indices. The bounds vary only alias tie-breaking."""
        import numpy as np

        x = np.asarray(inputs, dtype=np.float32)
        require(
            x.ndim == 2
            and x.shape[1] > 0
            and np.isfinite(x).all()
            and len(x) == len(visits)
            and all(type(n) is int and n >= 0 for n in visits)
            and sum(visits) > 0
            and 0 < inclusion <= 1
            and all(type(i) is int and 0 <= i < len(x) for i in (before, after)),
            "Invalid policy alias menu",
        )
        # Float32 is the learner's input precision. Canonicalize signed zero
        # on a copy so a byte key never distinguishes two numeric zeros.
        keys = [row.tobytes() for row in x + np.float32(0)]
        groups = defaultdict(list)
        for key, n in zip(keys, visits, strict=True):
            groups[key].append(n)

        total, high = sum(visits), max(visits)
        self.menus += 1
        self.repeated += int(len(groups) < len(x))
        for name, i in (("before", before), ("after", after)):
            scores = groups[keys[i]]
            self.bounds[name + "_min"] += int(min(scores) == high)
            self.bounds[name + "_max"] += int(max(scores) == high)

        ambiguous = leader = mixed = False
        for counts in groups.values():
            if len(counts) == 1 or min(counts) == max(counts):
                continue
            ambiguous = True
            leader |= max(counts) == high
            zeros = counts.count(0)
            mixed |= zeros > 0
            mass = sum(counts)
            positive = len(counts) - zeros
            # At the best achievable group probability mass / total,
            # each visited member gets mass / (total * multiplicity).
            # Separate within-positive disagreement from the cost of the
            # inverse-inclusion correction for sampled negative aliases.
            loss = math.fsum((n / total) * math.log(n * positive / mass) for n in counts if n)
            penalty = (mass / total) * math.log1p(zeros / (positive * inclusion))
            self.visit_floor += loss
            self.corrected_floor += loss + penalty
        self.ambiguous += int(ambiguous)
        self.ambiguous_leaders += int(leader)
        self.mixed_zero += int(mixed)

    def report(self):
        """Counts on recorded menus and unweighted mean lower bounds in nats."""
        return dict(
            menus=self.menus,
            repeated=self.repeated,
            ambiguous=self.ambiguous,
            ambiguous_leaders=self.ambiguous_leaders,
            mixed_zero=self.mixed_zero,
            visited_kl_floor=self.visit_floor / max(1, self.menus),
            corrected_kl_floor=self.corrected_floor / max(1, self.menus),
            **self.bounds,
        )
