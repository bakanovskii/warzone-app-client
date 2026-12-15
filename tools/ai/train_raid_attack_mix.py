"""Refit the archived attacker on paid forks and native search distributions."""

import json
import math
from collections import Counter, defaultdict

import torch
from torch.nn.utils.rnn import pad_sequence

if __package__:
    from . import train_raid_league_attack as league
    from .collect_raid_attack import NEGATIVES
else:
    import train_raid_league_attack as league
    from collect_raid_attack import NEGATIVES

# Separate normalization keeps frequent search roots from drowning out rare wins.
WEIGHT = {"wins": 1.0, "stars": 0.3, "search": 0.15}
# Keep practice on cashing out, but reserve the full stars budget for
# comparisons between two continuations when separate_exits is enabled.
EXIT_WEIGHT = 0.05


def _correction(root, steps):
    """Reconstruct inclusion probabilities after the worker compressed each fork."""
    visits, actions = root["visits"], root.get("actions")
    budget, legal = root.get("budget"), root.get("legal")
    if (
        type(budget) is not int
        or budget < 1
        or sum(visits) != budget
        or type(legal) is not int
        or legal < len(visits)
        or len(visits) < 2
        or not isinstance(actions, list)
        or len(actions) != len(visits)
        or any(not isinstance(a, (dict, str)) or not a for a in actions)
        or len({json.dumps(a, sort_keys=True) for a in actions}) != len(actions)
    ):
        raise ValueError("Invalid sampled attack root or visit budget")
    kept = {i for i, n in enumerate(visits) if n}
    for step in steps:
        j = step["chosen"]
        if (
            root.get("state_digest") != step["state_digest"]
            or step["actions"][j] not in actions
            or len(step.get("visits", [])) != len(step["actions"])
        ):
            raise ValueError("Search target does not identify the played attack root")
        i = actions.index(step["actions"][j])
        if root["inputs"][i] != step["inputs"][j] or visits[i] != step["visits"][j]:
            raise ValueError("Search target disagrees with a played attack command")
        kept.add(i)
    sampled = len(actions) - len(kept)
    eligible = legal - len(kept)
    if sampled != min(NEGATIVES, eligible):
        raise ValueError("Incomplete attack negative sample")
    # Inverse inclusion weights estimate the full softmax denominator. The
    # always-present actions, including a forced Finish, have unit weight.
    correction = math.log(eligible / sampled) if sampled else 0.0
    return torch.tensor([0.0 if i in kept else correction for i in range(len(actions))])


def _targets(row, states, counts):
    profiles = defaultdict(list)
    for name, trajectory in row["attack_trajectories"].items():
        (step,) = trajectory
        profiles[step["ply"]].append(name)
    if not profiles or row["attack_trajectories"].keys() != row["opponents"].keys():
        raise ValueError("Missing controlled attack profiles")
    labelled = set()
    for ply, names in profiles.items():
        if len(names) != 2:
            raise ValueError("Expected one pair per probed ply")
        pair = dict(row)
        for key in ("attack_trajectories", "opponents"):
            pair[key] = {name: row[key][name] for name in names}
        # Validates states, continuations, legal command arrays and official payouts.
        pairs = league.branch_examples(pair, counts, states, controlled=True)
        if pairs:
            labelled.add(ply)
            ((x, label, _),) = pairs
            scores = [pair["opponents"][n][row["defender"]]["payout"]["stars"] for n in names]
            target = torch.zeros(2)
            target[label] = 1
            yield ("wins" if 0 in scores else "stars"), x, target, torch.zeros(2)

    yield from _finish_targets(row, profiles, counts, labelled)
    seen = set()
    for root in row.get("search_targets", []):
        ply, visits = root["ply"], root["visits"]
        if type(ply) is not int or ply not in profiles or ply in seen:
            raise ValueError("Expected a single search target per probed attack ply")
        seen.add(ply)
        x = torch.as_tensor(root["inputs"], dtype=torch.float32)
        if (
            x.shape != (len(visits), league.WIDTH)
            or not torch.isfinite(x).all()
            or any(type(n) is not int or n < 0 for n in visits)
        ):
            raise ValueError("Invalid native search visits or input matrix")
        if root.keys() == {"ply", "inputs", "visits"}:
            # Previous collectors kept the first three unvisited commands.
            # The full number of negatives is unknown. Keep paid labels only.
            counts["legacy_search_skipped"] += 1
            continue
        steps = [row["attack_trajectories"][n][0] for n in profiles[ply]]
        offsets = _correction(root, steps)
        yield "search", x, torch.tensor(visits, dtype=torch.float32) / sum(visits), offsets


def _finish_targets(row, profiles, counts, labelled):
    """Compare the original continuation to a separately executed immediate exit."""
    seen = set()
    for probe in row.get("finish_pairs", []):
        ply, anchor = probe["ply"], probe["anchor"]
        if type(ply) is not int or ply in seen or anchor not in profiles.get(ply, ()):
            raise ValueError("Invalid or duplicate exit comparison")
        seen.add(ply)
        (step,) = row["attack_trajectories"][anchor]
        if any(probe[k] != step[k] for k in ("state_digest", "continuation_digest")) or any(
            t[0]["actions"][t[0]["chosen"]] == "finish"
            for t in (row["attack_trajectories"][n] for n in profiles[ply])
        ):
            raise ValueError("Exit comparison does not match the controlled fork")
        if (
            "finish" in step["actions"]
            and probe["inputs"] != step["inputs"][step["actions"].index("finish")]
        ):
            raise ValueError("Mismatched exit features")
        x = torch.tensor([step["inputs"][step["chosen"]], probe["inputs"]], dtype=torch.float32)
        if x.shape != (2, league.WIDTH) or not torch.isfinite(x).all():
            raise ValueError("Invalid exit features")
        payout = probe["outcome"]
        stop = league.branch_stars(payout, counts)
        if stop is None or payout.get("plies") != ply + 1:
            raise ValueError("Exit probe must settle immediately")
        result = row["opponents"][anchor][row["defender"]]
        # The original pair has already validated and counted this outcome.
        play = league.branch_stars(result, Counter())
        counts["extra_exits"] += 1
        if play is None or play == stop or torch.equal(x[0], x[1]):
            continue
        counts["extra_exit_labels"] += 1
        if ply not in labelled:
            counts["labelled_states"] += 1
            counts["used"] += 1
        target = torch.tensor([float(play > stop), float(stop > play)])
        yield ("wins" if min(play, stop) == 0 else "stars"), x, target, torch.zeros(2)


# v9 ArchivedAttackContext in lab/policy.rs. The score is measured before play.
STARS_INPUT = 104
FINISH_INPUT = 109
# Pinsker: mean total variation <= 0.1 for the sampled menu distributions
# in each phase when mean KL(parent || candidate) <= 0.02 nats.
MAX_PHASE_KL = 0.02


def _phase(x):
    score = x[0, STARS_INPUT]
    if not torch.all(x[:, STARS_INPUT] == score) or not any(
        math.isclose(float(score), stars / 3, abs_tol=1e-6) for stars in range(4)
    ):
        raise ValueError("Invalid v9 pre-action star count")
    return "late" if score > 0 else "early"


def examples(rows, *, guard_stars=False, separate_exits=False):
    """Preserve split integrity and give each contributing family equal mass per loss."""
    if type(separate_exits) is not bool:
        raise ValueError("Expected boolean separate_exits")
    counts = {split: Counter() for split in ("train", "valid")}
    grouped = {s: {k: defaultdict(list) for k in WEIGHT} for s in counts}
    if separate_exits:
        for split in counts:
            grouped[split]["exits"] = defaultdict(list)
    if guard_stars:
        # Keep the protected validation slices separate from training targets.
        for key in ("late_stars", "early_menu", "late_menu"):
            grouped["valid"][key] = defaultdict(list)
    splits, states, layouts, defenders = {}, {}, {}, {}
    seen = set()
    for row in rows:
        family, split, defender = row["family"], row["split"], row["defender"]
        if not all(isinstance(k, str) and k.strip() for k in (family, defender)):
            raise ValueError("Missing attack family or opponent")
        if split not in counts or splits.setdefault(family, split) != split:
            raise ValueError("Invalid or overlapping attack split")
        if (family, defender) in seen:
            raise ValueError("Duplicate attack family and defender")
        seen.add((family, defender))
        if "layout_digest" in row:
            layout = league.check_digest(row["layout_digest"], "layout_digest")
            if layouts.setdefault(layout, family) != family:
                raise ValueError("Repeated attack layout under a different family")
        if "defence_sha256" in row:
            digest = league.check_digest(row["defence_sha256"], "defence_sha256")
            if defenders.setdefault(defender, digest) != digest:
                raise ValueError("Changed attack opponent under the same name")
        counts[split]["rows"] += 1
        for key, x, target, offsets in _targets(row, states, counts[split]):
            if separate_exits and key != "search":
                # This includes a finish in the primary paid pair as well as
                # optional immediate exits supplied by the collector.
                finish = x[:, FINISH_INPUT]
                if not torch.all((finish == 0) | (finish == 1)) or finish.sum() > 1:
                    raise ValueError("Invalid v9 pair exit markers")
                if finish.any():
                    counts[split]["exit_" + key] += 1
                    key = "exits"
            grouped[split][key][family].append((x, target, offsets))
            if guard_stars:
                phase = _phase(x)
                if split == "valid" and key == "search":
                    grouped[split][phase + "_menu"][family].append((x, target, offsets))
                # Easy wins over immediate exits must not hide a regression in
                # choosing how to play on. Always compare two continuations.
                if (
                    split == "valid"
                    and key == "stars"
                    and phase == "late"
                    and not x[:, FINISH_INPUT].any()
                ):
                    grouped[split]["late_stars"][family].append((x, target, offsets))

    data = {}
    for split, tasks in grouped.items():
        data[split] = {}
        for key, families in tasks.items():
            items = [
                (x, target, 1 / (len(families) * len(group)), offsets)
                for group in families.values()
                for x, target, offsets in group
            ]
            data[split][key] = items
            counts[split][key] = len(items)
            counts[split][key + "_families"] = len(families)
    return data["train"], data["valid"], counts


def _batches(tasks, device):
    for key, items in tasks.items():
        for start in range(0, len(items), league.BATCH):
            x, targets, weights, offsets = zip(*items[start : start + league.BATCH], strict=True)
            inputs = pad_sequence(x, batch_first=True)
            mask = torch.arange(inputs.shape[1])[None, :] < torch.tensor(list(map(len, x)))[:, None]
            yield (
                key,
                inputs.to(device),
                mask.to(device),
                pad_sequence(targets, batch_first=True).to(device),
                torch.tensor(weights, device=device),
                pad_sequence(offsets, batch_first=True).to(device),
            )


def _log_policy(model, x, mask, offsets):
    return (model(x).squeeze(-1) + offsets).masked_fill(~mask, -1e5).log_softmax(-1)


@torch.no_grad()
def _evaluate(model, batches, epoch, *, anchor=None, separate_exits=False):
    losses = Counter()
    accuracy = Counter()
    changes = defaultdict(Counter)
    for key, x, mask, target, weight, offsets in batches:
        logp = _log_policy(model, x, mask, offsets)
        if key.endswith("_menu"):
            ref = _log_policy(anchor, x, mask, offsets)
            kl = (ref.exp() * (ref - logp)).sum(-1).clamp_min(0)
            losses[key + "_kl"] += float((kl * weight).sum())
            continue
        losses[key] -= float(((logp * target).sum(-1) * weight).sum())
        if key in ("wins", "stars", "late_stars", "exits"):
            # A tied policy is indifferent, irrespective of command sort order.
            margin = (logp * (2 * target - 1)).sum(-1)
            correct = (margin > 0).float() + 0.5 * (margin == 0).float()
            accuracy[key] += float((correct * weight).sum())
            if separate_exits:
                # Counts expose movement between ranks alongside family-weighted
                # accuracy. A tie lies between choosing the worse and better move.
                ref = _log_policy(anchor, x, mask, offsets)
                previous = (ref * (2 * target - 1)).sum(-1)
                shift = margin.sign() - previous.sign()
                changes[key].update(
                    pairs=len(shift),
                    better=int((shift > 0).sum()),
                    worse=int((shift < 0).sum()),
                )
    # Search is a training signal. Selection depends only on held-out paid outcomes.
    return dict(
        epoch=epoch,
        win_accuracy=accuracy["wins"],
        stars_accuracy=accuracy["stars"],
        late_stars_accuracy=accuracy["late_stars"],
        **(dict(exits_accuracy=accuracy["exits"], changes=dict(changes)) if separate_exits else {}),
        **losses,
        loss=losses["wins"] + WEIGHT["stars"] * losses["stars"],
    )


def _violations(item, before):
    failed = []
    if "exits_accuracy" in before and item["exits_accuracy"] < before["exits_accuracy"]:
        failed.append("exits_accuracy")
    for key in ("stars", "late_stars"):
        if item[key] > before[key]:
            failed.append(key + "_loss")
        if item[key + "_accuracy"] < before[key + "_accuracy"]:
            failed.append(key + "_accuracy")
    for key in ("early_menu_kl", "late_menu_kl"):
        if item[key] > MAX_PHASE_KL:
            failed.append(key)
    return failed


def _improves(item, before, best):
    if "exits_accuracy" in before:
        # A smaller training surrogate alone cannot authorize an unchanged
        # policy. Prefer the largest held-out gain, with wins first.
        def rank(candidate):
            return candidate["win_accuracy"], candidate["stars_accuracy"]

        if rank(item) <= rank(before) or rank(item) < rank(best):
            return False
        best = before if rank(item) > rank(best) else best
    return (
        item["win_accuracy"] >= before["win_accuracy"]
        and item["wins"] <= before["wins"]
        and item["loss"] < best["loss"]
    )


def fit(
    parent,
    allrows,
    *,
    device,
    seed,
    epochs=12,
    min_win_families=1,
    guard_stars=False,
    separate_exits=False,
):
    """Fit every v9 layer. Keep epoch zero if paid tuning evidence is insufficient."""
    if type(min_win_families) is not int or min_win_families < 1:
        raise ValueError("Expected a positive minimum number of win families")
    if type(guard_stars) is not bool:
        raise ValueError("Expected boolean guard_stars")
    if separate_exits and not guard_stars:
        raise ValueError("Separate exits require guard_stars")
    if guard_stars and (parent.get("finish_head") or parent.get("sustained_fire_head")):
        raise ValueError("Cannot measure drift of unmodelled native attack heads")
    train, valid, counts = examples(allrows, guard_stars=guard_stars, separate_exits=separate_exits)
    weights = WEIGHT | {"exits": EXIT_WEIGHT} if separate_exits else WEIGHT
    info = dict(counts=counts, seed=seed, history=[], selected=dict(epoch=0))
    if guard_stars:
        info["guard"] = dict(max_phase_kl=MAX_PHASE_KL, violations=[])
        if separate_exits:
            info["guard"]["weights"] = weights
            if counts["valid"]["exits_families"] < min_win_families:
                return parent, dict(info, reason="Insufficient independent exit comparisons")
        if (
            any(
                counts["valid"][task + "_families"] < min_win_families
                for task in ("late_stars", "early_menu", "late_menu")
            )
            or not train["search"]
        ):
            return parent, dict(info, reason="Insufficient phase-specific protection data")
    if not train["wins"] or not valid["wins"]:
        return parent, dict(info, reason="Missing win-changing pairs")
    if counts["valid"]["wins_families"] < min_win_families:
        return parent, dict(info, reason="Insufficient independent tuning families")
    torch.manual_seed(seed)
    anchor = league.network(parent, device).requires_grad_(False)
    model = league.network(parent, device)
    # The KL gradient is zero on step one. Keep that first step small too.
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.0001 if guard_stars else 0.0004)
    tune = list(_batches(valid, device))
    before = best = _evaluate(anchor, tune, 0, anchor=anchor, separate_exits=separate_exits)
    elected = parent
    info["history"].append(before)
    # Accumulate one exact family-balanced gradient across bounded minibatches.
    for epoch in range(1, epochs + 1):
        optimizer.zero_grad(set_to_none=True)
        for key, x, mask, target, weight, offsets in _batches(train, device):
            logp = _log_policy(model, x, mask, offsets)
            ref = _log_policy(anchor, x, mask, offsets)
            kl = (ref.exp() * (ref - logp)).sum(-1)
            ce = -(logp * target).sum(-1)
            if guard_stars and key == "search":
                loss = WEIGHT[key] * (ce + 0.2 * kl)
                # Preserve the parent's action distribution at tied and
                # unresolved roots as well. Emphasize play after a first star.
                loss = loss + (1 + (x[:, 0, STARS_INPUT] > 0).float()) * kl
                (loss * weight).sum().backward()
            else:
                (weights[key] * ((ce + 0.2 * kl) * weight).sum()).backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 3, error_if_nonfinite=True)
        optimizer.step()
        item = _evaluate(model, tune, epoch, anchor=anchor, separate_exits=separate_exits)
        info["history"].append(item)
        if guard_stars:
            failed = _violations(item, before)
            info["guard"]["violations"].append(failed)
            if failed:
                continue
        if _improves(item, before, best):
            elected, best = league.export(parent, model), item
    if (
        _evaluate(
            league.network(elected, device),
            tune,
            best["epoch"],
            anchor=anchor,
            separate_exits=separate_exits,
        )
        != best
    ):
        raise ValueError("Exported policy does not reproduce tuning metrics")
    return elected, dict(info, before=before, selected=best)
