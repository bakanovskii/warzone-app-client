"""Compare the same native orders across independently simulated garrisons.

Keep the selector separate from the outcomes of real continuations. A forecast
may guide the teacher, but it never becomes a recorded win or a training label.
"""

from dataclasses import dataclass
from math import isfinite
from statistics import mean


def _check_pair(orders):
    if (
        len(orders) != 2
        or any(type(i) is not int or i < 0 for i in orders)
        or orders[0] == orders[1]
    ):
        raise ValueError("Expected two distinct native menu indices, incumbent first")


def _aligned(orders, scenarios):
    _check_pair(orders)
    if not scenarios:
        raise ValueError("Missing defence scenarios")
    for guard, row in scenarios.items():
        if not guard or row.keys() != set(orders) or any(type(i) is not int for i in row):
            raise ValueError("Every garrison must cover both native orders")
        yield guard, tuple(row[i] for i in orders)


def _expected_stars(value):
    if type(value) is int:
        if value in range(4):
            return value
        raise ValueError("Invalid terminal star count")
    if not isinstance(value, (tuple, list)) or len(value) != 4:
        raise ValueError("Expected four probabilities or a terminal star count")
    if any(type(p) not in (int, float) or not isfinite(p) or p < 0 for p in value):
        raise ValueError("Invalid star probability")
    mass = sum(value)
    if abs(mass - 1) > 1e-5:
        raise ValueError("Expected normalized star probabilities")
    return sum(i * p for i, p in enumerate(value)) / mass


@dataclass(frozen=True)
class Forecast:
    selected: int
    scores: tuple[float, float]
    prefer_incumbent: int
    prefer_alternative: int


def choose(orders, forecasts):
    """Average equally across the supplied scenarios. Preserve the incumbent on ties.

    Pass {garrison: {native_index: [p0, p1, p2, p3]}} for a common decision
    horizon. A branch ending earlier uses its integer score, including zero
    for surrender. Finish free maneuvers before evaluating a nonterminal leaf.
    """
    pairs = [tuple(map(_expected_stars, row)) for _, row in _aligned(orders, forecasts)]
    scores = tuple(mean(column) for column in zip(*pairs, strict=True))
    return Forecast(
        orders[int(scores[1] > scores[0])],
        scores,
        sum(a > b for a, b in pairs),
        sum(a < b for a, b in pairs),
    )


@dataclass(frozen=True)
class PairEvidence:
    complete: int
    censored: int
    prefer_incumbent: int
    prefer_alternative: int

    @property
    def conflict(self):
        return bool(self.prefer_incumbent and self.prefer_alternative)


def evidence(orders, outcomes):
    """Count strict preferences from matched, completed games only.

    Use {garrison: {native_index: (stop, stars)}}. A stopped branch supplies
    no pair even when the map has collectible stars at the measurement limit.
    """
    complete = censored = old = new = 0
    for _, pair in _aligned(orders, outcomes):
        for stop, stars in pair:
            if stop == "limit":
                continue
            if (
                stop not in ("terminal", "surrender")
                or type(stars) is not int
                or stars not in range(4)
            ):
                raise ValueError("Expected a settled outcome or a measurement limit")
            if stop == "surrender" and stars:
                raise ValueError("Surrender cannot award stars")
        if any(stop == "limit" for stop, _ in pair):
            censored += 1
            continue
        a, b = pair[0][1], pair[1][1]
        complete += 1
        old += a > b
        new += b > a
    return PairEvidence(complete, censored, old, new)
