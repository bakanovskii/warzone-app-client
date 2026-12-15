"""Allocate previously unseen layout families to balanced, disjoint waves."""

import hashlib


def plan_waves(strata, *, generations, training_per_block, seed):
    """Split by pre-game attributes alone, with one control per wave in every block.

    strata maps each unique family to a sortable tuple such as (HP band, level).
    Sort by that tuple, break ties by seeded hash, shuffle within each block.
    An incomplete final block stays in reserve. The caller must merge similar
    layouts and exclude previously exposed families before scheduling.
    """
    if any(type(n) is not int or n < 1 for n in (generations, training_per_block)):
        raise ValueError("Need positive wave and training counts")
    if any(not isinstance(f, str) or not f.strip() for f in strata):
        raise ValueError("Missing family identity")

    def rank(family, role):
        return hashlib.sha256(f"{seed}/{role}/{family}".encode()).digest()

    width = training_per_block + generations
    families = sorted(strata, key=lambda f: (strata[f], rank(f, "order")))
    if len(families) // width * training_per_block < generations:
        raise ValueError("Not enough families for all waves")
    waves = [dict(train=[], valid=[]) for _ in range(generations)]
    used = len(families) // width * width
    cursor = 0
    for start in range(0, used, width):
        block = sorted(families[start : start + width], key=lambda f: rank(f, "split"))
        for i, family in enumerate(block[:generations]):
            waves[i]["valid"].append(family)
        for family in block[generations:]:
            waves[cursor % generations]["train"].append(family)
            cursor += 1
    return waves, families[used:]
