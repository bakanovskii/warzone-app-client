"""One resident PyTorch learner. Always resume the preceding student, including Adam and EMA."""

import io
import json
from copy import deepcopy

from .. import raid_experience, raid_search_targets
from . import reanalysis, retention
from .store import encode, fingerprint, require


def targets(games, side):
    if side == "defence":
        return raid_search_targets.extract(games)[0]
    require(side == "attack", "Unknown side")
    roots = []
    for g in games:
        for r in g["roots"]:
            x, y = r["inputs"], r["visits"]
            require(
                len(x) == len(y) >= 2
                and all(len(row) == 116 for row in x)
                and all(type(n) is int and n >= 0 for n in y)
                and sum(y) == r.get("teacher_budget", 32)
                and 0 < r["inclusion"] <= 1,
                "Invalid attack search",
            )
            roots.append((g["family"], x, y, r["inclusion"]))
    return roots


def policy_movement(roots, before, after, *, later=None):
    """Top raw policy score on the recorded menu. Tied visit leaders all count."""
    import numpy as np

    from .aliasing import MenuAliases

    def weights(model):
        return tuple(
            np.asarray([unit[k] for unit in model["hidden"]], dtype=np.float32)
            for k in ("weights", "bias", "output")
        )

    def best(x, params):
        w, b, u = params
        scores = np.maximum(x @ w.T + b, 0) @ u
        require(np.isfinite(scores).all(), "Invalid menu scores")
        return int(scores.argmax())

    old, new = weights(before), weights(after)
    delayed = weights(later) if later is not None else None
    transitions = {f"{i:03b}": 0 for i in range(8)}
    stats = dict(menus=len(roots), before=0, after=0, changed=0, gained=0, lost=0)
    aliases = MenuAliases()
    for _, inputs, visits, inclusion in roots:
        x = np.asarray(inputs, dtype=np.float32)
        i, j = best(x, old), best(x, new)
        aliases.add(x, visits, inclusion, i, j)
        high = max(visits)
        left, right = visits[i] == high, visits[j] == high
        stats["before"] += int(left)
        stats["after"] += int(right)
        stats["changed"] += int(i != j)
        stats["gained"] += int(right and not left)
        stats["lost"] += int(left and not right)
        if delayed is not None:
            retained = visits[best(x, delayed)] == high
            transitions[f"{int(left)}{int(right)}{int(retained)}"] += 1
    if delayed is not None:
        stats.update(
            transitions=transitions,
            gains_retained=transitions["011"],
            gains_forgotten=transitions["010"],
            previously_correct_lost=transitions["110"],
            later_gains=transitions["001"],
        )
    if aliases.ambiguous:
        stats["aliases"] = aliases.report()
    return stats


def retention_probe(store, parent, current_team):
    """Revisit a TRAIN menu before, immediately after and eight updates after its fit."""
    version = parent["version"] + 1
    fit = version - 8
    if fit < 1:
        return {}
    chain = [parent]
    for i in reversed(range(fit - 1, parent["version"])):
        checkpoint = store.find(f"students/{i}")
        require(
            checkpoint
            and checkpoint["version"] == i
            and fingerprint(checkpoint) == chain[-1]["parent"],
            "Broken retention history",
        )
        chain.append(checkpoint)
    before, after = chain[-1], chain[-2]
    sample = store.find(f"samples/{fit}")
    require(sample and fingerprint(sample["records"]) == after["samples"], "Changed training block")
    games = []
    seen = set()
    for row in sample["records"]:
        if row["refresh"]:
            continue
        shard = store.json(row["row"])
        family = row["family"]
        require(
            row["step"] == fit
            and family not in seen
            and all(
                shard[k]["family"] == family and shard[k]["split"] == "train"
                for k in ("attack", "defence")
            ),
            "Invalid retention sample",
        )
        seen.add(family)
        games.append(shard)
    require(games, "Missing fresh training examples")
    report = {}
    for j, side in [(0, "attack"), (2, "defence")]:
        roots = targets([g[side] for g in games], side)
        old, new, later = (
            json.loads(store.get(team[j])) for team in (before["team"], after["team"], current_team)
        )
        report[side] = dict(
            fit=fit,
            version=version,
            families=len(seen),
            **policy_movement(roots, old, new, later=later),
        )
    return report


def forward_probe(store, parent, batches):
    """Score the *previous* update on the incoming fresh TRAIN block before fitting it."""
    i = parent["version"]
    if not i:
        return {}
    previous = store.find(f"students/{i - 1}")
    sample = store.find(f"samples/{i + 1}")
    require(
        previous and fingerprint(previous) == parent["parent"] and sample, "Unbound forward check"
    )
    fresh = {r["family"] for r in sample["records"] if not r["refresh"]}
    require(
        fresh and fresh.isdisjoint(r["family"] for r in store.json(parent["memory"])),
        "Repeated fresh position",
    )
    report = {}
    for j, side in [(0, "attack"), (2, "defence")]:
        games = [row[side] for row in batches[0] if row[side]["family"] in fresh]
        require(
            len(games) == len(fresh)
            and {g["family"] for g in games} == fresh
            and all(g["split"] == "train" for g in games),
            "Incomplete fresh probe",
        )
        old, new = (json.loads(store.get(s["team"][j])) for s in (previous, parent))
        if side == "defence":
            roots, alignment = raid_search_targets.extract(games)
        else:
            roots = targets(games, side)
        report[side] = dict(version=i, families=len(fresh), **policy_movement(roots, old, new))
        if side == "defence":
            # Count each fresh trajectory once, before replay and optimization.
            report[side]["search_alignment"] = alignment
            from .objective import forecast

            exports = {"before": previous, "after": parent}
            if i > 1:
                exports["start"] = store.find("students/0")
            report[side]["forecast"] = forecast(
                games, {k: json.loads(store.get(s["team"][3])) for k, s in exports.items()}
            )
    return report


def validate_games(games, side):
    """Check Rust prediction parity against the actual actor snapshot, even for replay."""
    data = []
    for game, value in games:
        require(
            game["split"] == "train" and all(f["stock"] == f["played"] for f in game["frames"]),
            "Not a free training trajectory",
        )
        if any("attack_inputs" in f for f in game["frames"]):
            from .. import raid_opponent

            raid_opponent._dataset([game], game["model"], value, {game["family"]})
        data.append(game)
    require(len({g["family"] for g in data}) == len(data), "Duplicate replay")
    roots = targets(data, side)
    require(roots, "Missing search targets")
    return data, roots


def tensors(batch, side, device):
    import numpy as np
    import torch

    from .. import train_raid_line_value as val

    data, roots = validate_games(batch, side)
    if side == "defence":
        from .update_review import ordered_roots

        roots = ordered_roots(data, roots)
    weight, _ = reanalysis.focus_weights(data, roots, side)
    sizes = [len(x) for _, x, *_ in roots]

    def tensor(x):
        return torch.as_tensor(np.asarray(x, dtype=np.float32), device=device)

    x = tensor([r for _, menu, *_ in roots for r in menu])
    visits = tensor([n for _, _, counts, _ in roots for n in counts])
    norm = tensor([sum(y) for _, _, y, _ in roots])
    ids = torch.repeat_interleave(
        torch.arange(len(sizes), device=device),
        torch.tensor(sizes, device=device),
        output_size=len(x),
    )
    correction = torch.where(visits == 0, -tensor([z[-1] for z in roots]).log()[ids], 0)
    require(torch.isfinite(x).all().item(), "Nonfinite policy features")
    (obs, labels, w), _, counts = val.examples(data)
    observations = (tensor(obs), torch.as_tensor(labels, device=device), tensor(w))

    # Pad scalar scores only. Unique positions avoid floating-point atomic reductions.
    width = max(sizes)
    flat = torch.tensor(
        [j * width + k for j, n in enumerate(sizes) for k in range(n)], device=device
    )
    require(width * len(sizes) <= 2_000_000, "Policy padding exceeds allocation budget")

    def distribution(model):
        logits = model(x).squeeze(-1) + correction
        padded = logits.new_full((len(sizes) * width,), float("-inf"))
        padded = padded.index_copy(0, flat, logits)
        logp = padded.view(-1, width).log_softmax(-1)
        return logp.flatten().index_select(0, flat)

    return (
        distribution,
        visits / norm[ids],
        tensor(weight)[ids],
        observations,
        dict(counts, roots=len(roots), visits=int(visits.sum())),
    )


def contrasts(pairs, allowed, device, *, menus=None):
    import torch

    from .. import train_raid_line_value as val
    from ..raid_defence_pairs import mass

    rows, skipped = raid_experience.verified_targets(pairs, allowed)
    out = {}
    for key, items in rows.items():
        if not items:
            continue
        if key.startswith("value"):
            out[key] = val.contrast_batch(items, allowed, device)
        else:
            weights = menus.pair_weights(items) if menus else mass(items)
            out[key] = (
                torch.tensor([[a, b] for _, a, b in items], dtype=torch.float32, device=device),
                torch.tensor(weights, dtype=torch.float32, device=device),
            )
    return out, dict(counts={k: len(v) for k, v in rows.items()}, skipped=skipped)


def branch_targets(signals, pairs, device):
    """Keep actual settled outcomes aligned with the verified afterstate tensors."""
    import torch

    from ..raid_experience import verified_targets

    # Keep one label for each pair accepted by verified_targets, including its
    # float32 alias check. Do not use the outcomes of a multi-move continuation.
    labels = {"value": [], "value_stars": []}
    for r in signals:
        require(r.get("via_followup", False) is False, "Unverified follow-up")
        accepted, _ = verified_targets([r], {r["family"]})
        for key in labels:
            if accepted[key]:
                labels[key].append([r["better_stars"], r["worse_stars"]])
    out = {}
    for key, rows in labels.items():
        if not rows:
            continue
        x, _ = pairs[key]
        y = torch.tensor(rows, dtype=torch.long, device=device)
        require(x.shape[:2] == y.shape, "Different branch label count")
        payouts = x[..., 125:129]
        require(torch.equal(payouts[:, 0], payouts[:, 1]), "Different payout tables")
        settled = payouts.gather(-1, y.unsqueeze(-1)).squeeze(-1)
        out[key] = y, settled[:, 1] - settled[:, 0]
    return out


def branch_loss(logits, positions, targets):
    """Calibrate each branch and the payoff difference priced by the native search."""
    import torch.nn.functional as F

    from ..train_raid_line_value import honor_margin

    y, payout_gap = targets
    absolute = F.cross_entropy(logits.flatten(0, 1), y.flatten(), reduction="none")
    native = honor_margin(logits, positions)
    return 0.5 * (
        absolute.view_as(y).mean(1) + F.smooth_l1_loss(native, payout_gap, reduction="none")
    )


def networks(models, side, device):
    from .. import train_raid_full_policy as defence
    from .. import train_raid_league_attack as attack
    from .. import train_raid_line_value as val

    p, v = models
    pol = attack.network(p, device) if side == "attack" else defence.Head(p, 1).to(device)
    return pol, val.Head(val.training_head(v, True), 4).to(device)


def resume_optimizer(policy, value, state, smooth):
    """Restore both networks' moments together, including the unsmoothed value network."""
    import torch

    opt = torch.optim.Adam(
        [dict(params=policy.parameters(), lr=0.00028), dict(params=value.parameters(), lr=0.00045)],
        foreach=False,
    )
    prior_steps = prior_value = 0
    if state is not None:
        groups = state["optimizer"]["param_groups"]
        require(
            [group["lr"] for group in groups] == [group["lr"] for group in opt.param_groups],
            "Adam learning rates changed",
        )
        require(
            state["steps"] == state["value_steps"]
            and type(state["steps"]) is type(state["value_steps"]) is int
            and state["steps"] > 0,
            "Nonsequential Adam counters",
        )
        opt.load_state_dict(state["optimizer"])
        prior_steps, prior_value = state["steps"], state["value_steps"]
        if smooth:
            require(
                all(torch.isfinite(t).all().item() for t in state["raw_value"].values()),
                "Nonfinite raw value",
            )
            value.load_state_dict(state["raw_value"])
        for group, n in zip(opt.param_groups, (prior_steps, prior_value), strict=True):
            for param in group["params"]:
                record = opt.state.get(param, {})
                require("step" in record and float(record["step"]) == n, "Adam continuity")
                require(
                    all(
                        key in record
                        and record[key].shape == param.shape
                        and torch.isfinite(record[key]).all().item()
                        for key in ("exp_avg", "exp_avg_sq")
                    )
                    and (record["exp_avg_sq"] >= 0).all().item(),
                    "Invalid Adam moments",
                )
    return opt, prior_steps, prior_value


def update(
    models,
    side,
    state,
    batches,
    signals,
    allowed,
    device,
    steps=16,
    *,
    policy_kl=12,
    policy_contrast=1,
    branch_mix=0,
    anchor_export=False,
    defence_objective="control",
    defence_scale=1.0,
):
    """A defence retry keeps the full replay schedule and reduces the step size."""
    import math

    _check_defence_scale(defence_scale)
    require(defence_scale == 1 or side == "defence", "Only defence can reduce its step")
    require(
        type(policy_kl) in (float, int) and math.isfinite(policy_kl) and policy_kl >= 0,
        "Invalid policy anchor",
    )
    require(
        type(policy_contrast) in (float, int)
        and math.isfinite(policy_contrast)
        and policy_contrast >= 0,
        "Invalid policy contrast",
    )
    require(type(branch_mix) in (float, int) and 0 <= branch_mix <= 1, "Invalid branch mix")
    require(
        type(anchor_export) is bool and (not anchor_export or side == "defence"),
        "Only defence can anchor the exported value",
    )
    require(
        defence_objective == "control"
        or (
            side == "defence"
            and defence_objective in ("hold", "damage", "project")
            and not signals
            and not branch_mix
        ),
        "Expected an isolated defence objective without branch signals",
    )
    import torch

    from .. import train_raid_league_attack as attack
    from .. import train_raid_line_value as val
    from . import menu_loss, objective

    require(steps >= 4 and steps % 4 == 0 and len(batches) == 4, "Expected four replay slices")
    policy, value = networks(models, side, device)
    smooth = side == "defence"
    base = deepcopy(value.state_dict())
    menus = menu_loss.prepare(batches, policy.hidden.in_features, device) if smooth else None
    pairs, audit = contrasts(signals if smooth else [], allowed, device, menus=menus)
    if menus:
        menus.measure(policy, "before")
    branches = branch_targets(signals, pairs, device) if smooth and branch_mix else {}
    audit["branch_mix"] = branch_mix if smooth else 0
    before = retention.preferences(policy, value, pairs)
    opt, prior_steps, prior_value = resume_optimizer(policy, value, state, smooth)
    nominal_lrs = [group["lr"] for group in opt.param_groups]
    for group in opt.param_groups:
        group["lr"] *= defence_scale
    reports = []
    # Fresh and replay microbatches use a single reference snapshot and Adam state.
    with torch.no_grad():
        anchor_p, anchor_v = deepcopy(policy), deepcopy(value)
        if anchor_export:
            # Adam must follow the raw network. The simulator used the smoothed
            # export, so only change the reference for the value KL penalty.
            anchor_v.load_state_dict(base)
    for batch in batches:
        logp, target, w, obs, stats = tensors(batch, side, device)
        groups = menu_loss.overlap(batch, device) if menus else []
        corrections = []
        with torch.no_grad():
            p0 = logp(anchor_p)
            v0 = anchor_v(obs[0]).log_softmax(-1)
        for _ in range(steps // 4):
            opt.zero_grad(set_to_none=True)
            p = logp(policy)
            teacher = menu_loss.grouped_logp(p, groups) if groups else p
            loss = w @ (-target * teacher + policy_kl * p0.exp() * (p0 - p))
            if menus:
                loss = loss + menus.loss(policy)
            z = value(obs[0])
            if defence_objective == "control":
                win, stars = val.losses(z, obs[1])
                vkl = (v0.exp() * (v0 - z.log_softmax(-1))).sum(1)
                loss = loss + obs[2] @ (win + (0.25 if smooth else 0.125) * stars + 6 * vkl)
            else:
                hold, damage = objective.components(z, obs[1], obs[2])
                if defence_objective == "project":
                    supervised, ratio = objective.projected(value, hold, damage)
                    corrections.append(-ratio)
                else:
                    supervised = hold if defence_objective == "hold" else damage
                vkl = (v0.exp() * (v0 - z.log_softmax(-1))).sum(1)
                loss = loss + (supervised + 6 * (obs[2] @ vkl))
            for key, (pair, weight) in pairs.items():
                scale = 0.0625 if key.endswith("_stars") else 0.25
                if key.startswith("policy"):
                    scale *= policy_contrast
                if key in branches:
                    logits = value(pair)
                    margin = val.contrast_margin(logits, stars=key.endswith("_stars"))
                    ranking = torch.nn.functional.softplus(-margin)
                    cost = ranking.lerp(branch_loss(logits, pair, branches[key]), branch_mix)
                else:
                    margin = retention.gap(key, policy, value, pair)
                    cost = torch.nn.functional.softplus(-margin)
                loss = loss + scale * (weight @ cost)
            loss.backward()
            for model in (policy, value):
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1, error_if_nonfinite=True)
            opt.step()
        with torch.no_grad():
            end = logp(policy)
            if defence_objective != "control":
                stats["defence_objective"] = defence_objective
            if corrections:
                stats["hold_gradient_corrections"] = torch.stack(corrections).tolist()
            reports.append(
                dict(
                    stats,
                    loss=float(loss.detach()),
                    policy_kl=policy_kl,
                    policy_contrast=policy_contrast,
                    divergence=float(w @ (p0.exp() * (p0 - end))),
                    teacher_gain=float(w @ (target * (end - p0))),
                )
            )
    # Keep the new moments but never carry the retry's learning rates forward.
    for group, lr in zip(opt.param_groups, nominal_lrs, strict=True):
        group["lr"] = lr
    state = dict(
        optimizer=opt.state_dict(),
        steps=prior_steps + steps,
        value_steps=prior_value + steps,
    )
    if smooth:
        state["raw_value"] = {k: t.detach().cpu().clone() for k, t in value.state_dict().items()}
        # The parent's raw value can already be ahead of its exported EMA.
        with torch.no_grad():
            for k, t in value.state_dict().items():
                t.copy_(base[k].lerp(t, 0.2 * defence_scale))
    p, v = deepcopy(models)
    if smooth:
        policy.export(p)
    else:
        p = attack.export(p, policy)
    v["pvp_objective_head"] = val.training_head(v, True)
    value.export(v["pvp_objective_head"])
    for expected, model in zip(networks((p, v), side, device), (policy, value), strict=True):
        require(
            all(
                torch.equal(a, b)
                for a, b in zip(expected.parameters(), model.parameters(), strict=True)
            ),
            "Native export mismatch",
        )
    if menus:
        menus.measure(policy, "after")
    return (
        (p, v),
        state,
        dict(
            batches=reports,
            verified=audit,
            margins=[before, retention.preferences(policy, value, pairs)] if pairs else None,
            steps=state["steps"],
            value_steps=state["value_steps"],
            **({"defence_scale": defence_scale} if defence_scale != 1 else {}),
            **({"menus": menus.report} if menus else {}),
        ),
    )


def _check_defence_scale(scale):
    require(type(scale) in (float, int) and 0 < scale <= 1, "Invalid defence scale")


class Learner:
    def __init__(self, store, *, measure_transfer=False, compare_defence=None):
        self.store = store
        self.measure_transfer = measure_transfer
        if compare_defence is not None:
            require(
                set(compare_defence) == {"branch_mix", "policy_contrast"}
                and all(type(x) in (float, int) and 0 <= x <= 1 for x in compare_defence.values()),
                "Invalid defence experiment",
            )
        self.compare_defence = compare_defence
        self.ready = False

    def prepare(self):
        import torch

        if not self.ready:
            require(torch.cuda.is_available(), "CUDA unavailable")
            torch.set_num_threads(1)
            torch.set_num_interop_threads(1)
            torch.use_deterministic_algorithms(True)
            torch.backends.cuda.matmul.allow_tf32 = False
            torch.cuda.set_per_process_memory_fraction(
                min(0.25, 1024**3 / torch.cuda.get_device_properties(0).total_memory)
            )
            self.ready = True

    def __call__(self, parent, batches, signals, allowed, *, defence_scale=1.0):
        import torch

        _check_defence_scale(defence_scale)
        require(
            defence_scale == 1 or self.compare_defence is None,
            "Cannot combine a defence retry with compare_defence",
        )
        require(self.ready, "Initialize CUDA before starting concurrent planning")
        age = parent["offset"] + parent["version"]
        torch.manual_seed(191226 + age)
        team = list(parent["team"])
        state = {}
        if parent["adam"]:
            state = torch.load(
                io.BytesIO(self.store.get(parent["adam"])), map_location="cpu", weights_only=True
            )
            require(state["weights"] == team[:4], "Optimizer belongs to different learner")
            require(
                all(state[side]["steps"] == 16 * age for side in ("attack", "defence")),
                "Stale learner checkpoint",
            )
        else:
            require(age == 0, "Missing optimizer")
        forward = forward_probe(self.store, parent, batches) if self.measure_transfer else {}
        new_state = {}
        stats = {}
        for i, side in enumerate(("attack", "defence")):
            old = [json.loads(self.store.get(k)) for k in team[2 * i : 2 * i + 2]]
            values = {
                k: json.loads(self.store.get(k))
                for k in {r[side + "_value"] for batch in batches for r in batch}
            }
            rows = [[(r[side], values[r[side + "_value"]]) for r in batch] for batch in batches]
            experiment = self.compare_defence if side == "defence" else None
            if experiment is not None:
                # The control follows its own Adam moments and unsmoothed value
                # weights from here on. It never supplies trajectories or labels.
                if parent["version"] == 0 and "control" not in parent:
                    reference = old
                    control_state = deepcopy(state.get(side))
                else:
                    prior = (
                        parent["control"]
                        if not parent["version"]
                        else parent["updates"]["defence"]["control"]
                    )
                    keys = prior["weights"]
                    control_state = state["control"]
                    require(
                        keys == state["control_weights"]
                        and prior["steps"]
                        == control_state["steps"]
                        == control_state["value_steps"]
                        == 16 * age,
                        "Wrong control checkpoint",
                    )
                    reference = [json.loads(self.store.get(k)) for k in keys]
                control, control_adam, control_report = update(
                    reference, side, control_state, rows, signals, allowed, "cuda"
                )
                require(control_report["steps"] == 16 * (age + 1), "Control optimizer reset")
                new_state["control"] = control_adam
                new_state["control_weights"] = [self.store.put(encode(m)) for m in control]
            options = experiment or {}
            if side == "defence" and defence_scale != 1:
                options = dict(defence_scale=defence_scale)
            models, adam, report = update(
                old, side, state.get(side), rows, signals, allowed, "cuda", **options
            )
            if experiment is not None:
                report["control"] = dict(
                    weights=new_state["control_weights"], steps=control_report["steps"]
                )
            require(
                report["steps"] == report["value_steps"] == 16 * (age + 1),
                "Optimizer reset",
            )
            new_state[side] = adam
            stats[side] = report
            if side in forward:
                report["previous_on_fresh"] = forward[side]
            team[2 * i : 2 * i + 2] = [self.store.put(encode(model)) for model in models]
        if self.measure_transfer:
            for side, probe in retention_probe(self.store, parent, team).items():
                stats[side]["retention"] = probe
        new_state["weights"] = team[:4]
        buf = io.BytesIO()
        torch.save(new_state, buf)
        return team, self.store.put(buf.getvalue()), stats
