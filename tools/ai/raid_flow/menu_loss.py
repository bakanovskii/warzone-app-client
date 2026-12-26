"""Fit the defence policy to settled alternatives at the same TRAIN decision."""

import re
from array import array
from collections import Counter

from .. import raid_experience, raid_search_targets
from ..raid_defence_pairs import mass
from .store import fingerprint, require


def _checked(game, width):
    menu = game["verified_menu"]
    require(
        isinstance(menu, dict)
        and menu.get("split") == game["split"] == "train"
        and isinstance(game["family"], str)
        and game["family"].strip()
        and menu.get("family") == game["family"]
        and type(menu.get("reply")) is int
        and menu["reply"] > 0,
        "Unbound TRAIN menu",
    )
    frames = [fr for fr in game["frames"] if fr["reply"] == menu["reply"]]
    require(len(frames) == 1 and "search_target" in frames[0], "Missing menu decision")
    frame = frames[0]
    inputs, _, stock, *_ = raid_search_targets._teacher(frame)
    indices = frame["search_target"]["source_indices"]
    fields = ("scores", "inputs", "sources", "actions", "digests")
    require(
        all(isinstance(menu.get(k), list) for k in fields)
        and all(len(menu[k]) == len(menu["scores"]) for k in fields)
        and 2 <= len(menu["scores"]) <= min(8, frame["legal"]),
        "Invalid menu size",
    )
    scores, rows, sources, actions, digests = (menu[k] for k in fields)
    n = len(scores)
    require(
        all(type(s) is int and 0 <= s <= 3 for s in scores)
        and min(scores) < max(scores)
        and game["stop"] == "terminal"
        and scores[0] == game["stars"] == game["payout"]["stars"]
        and all(isinstance(d, str) and re.fullmatch("[0-9a-f]{64}", d) for d in digests)
        and len(set(digests)) == n
        and digests[0] == game["digest"],
        "Invalid menu outcomes",
    )
    require(
        all(type(i) is int and 0 <= i < frame["legal"] for i in sources)
        and len(set(sources)) == len({fingerprint(a) for a in actions}) == n
        and sources[0] == indices[stock]
        and actions[0] == frame["stock"] == frame["played"]
        and rows[0] == frame["policy_inputs"]
        and width in (105, 113),
        "Changed menu actions or stock",
    )
    # Native inference sees float32. Some planner offers are absent from
    # the sampled teacher target, so compare only shared source indices.
    features = [tuple(raid_experience._features(dict(x=x), "x", width)) for x in rows]
    labels = {}
    for x, stars in zip(features, scores, strict=True):
        require(labels.setdefault(x, stars) == stars, "Conflicting float32 menu aliases")
    observed = dict(zip(indices, inputs, strict=True))
    for i, x in zip(sources, features, strict=True):
        require(
            x[105:] == features[0][105:]
            and (i not in observed or x == tuple(array("f", observed[i]))),
            "Changed menu policy inputs",
        )
    return set(features)


def prepare(batches, width, device):
    """Collect once from the full block. Rotated slices may omit entire families."""
    examples = {}
    for i, batch in enumerate(batches):
        for game, _ in batch:
            family = game["family"]
            if i == 0 and "verified_menu" in game:
                require(family not in examples, "Repeated menu family")
                examples[family] = game
            elif "verified_menu" in game or family in examples:
                require(game == examples.get(family), "Changed replay menu")
    return Menus(examples, width, device) if examples else None


class Menus:
    def __init__(self, examples, width, device):
        import torch
        from torch.nn.utils.rnn import pad_sequence

        self.features = {f: _checked(game, width) for f, game in examples.items()}
        menus = [game["verified_menu"] for game in examples.values()]
        groups = [0.25 if min(m["scores"]) == 0 else 0.0625 for m in menus]
        counts = Counter(groups)
        self.report = dict(count=len(menus), holds=counts[0.25], stars_only=counts[0.0625])
        self.weights = torch.tensor([g / counts[g] for g in groups], device=device)
        self.x = pad_sequence(
            [torch.tensor(m["inputs"], dtype=torch.float32) for m in menus], batch_first=True
        ).to(device)
        self.scores = pad_sequence(
            [torch.tensor(m["scores"]) for m in menus], batch_first=True, padding_value=4
        ).to(device)
        self.invalid = self.scores == 4
        self.worse = self.scores != self.scores.amin(dim=1, keepdim=True)

    def loss(self, policy):
        """Maximize total probability of any best action, without ranking tied winners."""
        z = policy(self.x).squeeze(-1)
        total = z.masked_fill(self.invalid, -float("inf")).logsumexp(1)
        best = z.masked_fill(self.worse, -float("inf")).logsumexp(1)
        return self.weights @ (total - best)

    def measure(self, policy, when):
        import torch

        with torch.no_grad():
            logits = policy(self.x).squeeze(-1).masked_fill(self.invalid, -torch.inf)
            choice = logits.argmax(1, keepdim=True)
            self.report["top1_" + when] = int((~self.worse.gather(1, choice)).sum())
            self.report["stars_" + when] = int(self.scores.gather(1, choice).sum())

    def pair_weights(self, items):
        """Keep all raw margins for retention while counting covered policy pairs once."""
        keep = []
        for f, a, b in items:
            xs = self.features.get(f)
            keep.append(not xs or any(tuple(array("f", x)) not in xs for x in (a, b)))
        remaining = iter(mass([row for row, use in zip(items, keep, strict=True) if use]))
        return [next(remaining) if use else 0.0 for use in keep]


def overlap(batch, device):
    """Locate checked actions in the flattened, sparsely sampled teacher roots."""
    import torch

    offset = 0
    groups = []
    for game, _ in batch:
        menu = game.get("verified_menu")
        for frame in game["frames"]:
            target = frame.get("search_target")
            if not target or len(target["visits"]) <= 1:
                continue
            if menu and menu["reply"] == frame["reply"]:
                ids = [
                    offset + j
                    for j, i in enumerate(target["source_indices"])
                    if i in menu["sources"]
                ]
                if len(ids) > 1:
                    groups.append(torch.tensor(ids, device=device))
            offset += len(target["visits"])
    return groups


def grouped_logp(logp, groups):
    """Pool only the teacher CE. Keep the original inclusion correction and KL."""
    for indices in groups:
        combined = logp.index_select(0, indices).logsumexp(0)
        logp = logp.index_copy(0, indices, combined.expand_as(indices))
    return logp
