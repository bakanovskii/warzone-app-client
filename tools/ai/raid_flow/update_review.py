"""Verify TRAIN decisions and compare complete defence updates before planner fitting."""

import asyncio
from collections import Counter

from . import panels
from .native import LEAGUE
from .store import fingerprint, require

RETRY_SCALE = 0.25


def checked_game(store, parent, record, train):
    card = store.json(record["card"])
    game = store.json(record["row"])["defence"]
    actor = record["defence_actor"]
    require(
        card["split"] == game["split"] == "train"
        and card["family"] == game["family"] == record["family"]
        and card["family"] in train
        and record["actor_version"] == parent["version"]
        and record["step"] == parent["version"] + 1
        and "verified_order" not in game
        and "verified_menu" not in game
        and isinstance(actor, list)
        and len(actor) == 2
        and game["attack"] == fingerprint(actor)
        and game["model"] == fingerprint([LEAGUE, *parent["team"][2:]]),
        "Unbound defence review",
    )
    return card, actor, game


def checked_menu(proof, rec, game):
    require(
        proof["card"] == rec["card"]
        and proof["row"] == rec["row"]
        and type(proof["random_reply"]) is bool
        and (proof["status"] == "verified") == (proof["menu"] is not None),
        "Changed defence menu source",
    )
    menu = proof["menu"]
    if menu is None:
        return None
    frames = [f for f in game["frames"] if f["reply"] == proof["reply"]]
    require(len(frames) == 1, "Missing defence menu decision")
    frame = frames[0]
    scores = menu["scores"]
    require(
        menu["split"] == "train"
        and menu["family"] == game["family"]
        and menu["reply"] == proof["reply"]
        and 2 <= len(scores) <= 8
        and all(type(s) is int and s in range(4) for s in scores)
        and min(scores) < max(scores)
        and scores[0] == panels.score(game)
        and menu["digests"][0] == game["digest"]
        and all(len(menu[k]) == len(scores) for k in ("actions", "inputs", "sources", "digests"))
        and menu["actions"][0] == frame["stock"] == frame["played"]
        and menu["inputs"][0] == frame["policy_inputs"],
        "Unbound defence menu",
    )
    return menu


def menu_inputs(store, parent, records, train, batches, mode):
    """Audit and fit use identical simulations. Only the fit arm receives new targets."""
    require(mode in ("audit", "train"), "Invalid defence menu inputs")
    counts = Counter()
    targets = {}
    for rec in records:
        _, _, game = checked_game(store, parent, rec, train)
        proof = store.json(rec["outcome_test"])
        menu = checked_menu(proof, rec, game)
        counts[proof["status"]] += 1
        counts["random" if proof["random_reply"] else "priority"] += 1
        if menu is None:
            continue
        targets[rec["family"]] = menu
        scores = menu["scores"]
        counts["choices"] += len(scores)
        counts["ties_at_best"] += scores.count(min(scores)) > 1
        counts["rescues"] += scores[0] > 0 and min(scores) == 0
        counts["holds"] += scores[0] == 0
        counts["fresh"] += not rec["refresh"]
        counts["random_verified"] += int(proof["random_reply"])
    require(len(targets) == counts["verified"], "Repeated defence menu")
    if mode == "train":
        for batch in batches:
            for row in batch:
                game = row["defence"]
                if game["family"] in targets:
                    row["defence"] = dict(game, verified_menu=targets[game["family"]])
    return dict(counts, mode=mode)


def verified_inputs(store, parent, records, train, batches, signals, allowed):
    """Add verified contrasts to the current step only. Keep the replay journal raw."""
    known = {fingerprint(x) for x in signals}
    fixes = {}
    counts = Counter()
    for rec in records:
        _, _, game = checked_game(store, parent, rec, train)
        proof = store.json(rec["outcome_test"])
        require(
            proof.get("card") == rec["card"]
            and proof.get("row") == rec["row"]
            and proof["stock_stars"] == game["stars"],
            "Changed outcome source",
        )
        f = rec["family"]
        pair = proof["pair"]
        counts[proof["status"]] += 1
        if pair is None:
            require(proof["target"] is None and proof["status"] != "verified", "Missing contrast")
            continue
        target = proof["target"]
        before, after = proof["stock_stars"], proof["teacher_stars"]
        require(
            proof["status"] == "verified"
            and pair["split"] == "train"
            and pair["verified"] is True
            and pair["family"] == target["family"] == f
            and before == panels.score(game)
            and type(before) is int
            and type(after) is int
            and 0 <= min(before, after) < max(before, after) <= 3
            and [pair["better_stars"], pair["worse_stars"]] == sorted([before, after])
            and target["reply"] == proof["reply"],
            "Unbound outcome comparison",
        )
        frames = [fr for fr in game["frames"] if fr["reply"] == target["reply"]]
        require(len(frames) == 1, "Missing training decision")
        original = frames[0]["search_target"]
        stock, choice = target["stock_index"], target["selected_index"]
        require(
            all(type(i) is int and 0 <= i < len(original["inputs"]) for i in (stock, choice))
            and stock == original["stock_index"]
            and choice == original["selected_index"]
            and stock != choice,
            "Changed teacher decision",
        )
        better, worse = (stock, choice) if before < after else (choice, stock)
        require(
            original["inputs"][better] == pair["policy_better"]
            and original["inputs"][worse] == pair["policy_worse"],
            "Changed outcome features",
        )
        counts["stock_better" if before < after else "teacher_better"] += 1
        if original["visits"][better] < original["visits"][worse]:
            # Exchange only the two compared masses. Other actions, sparsity,
            # inclusion probabilities and total visit budget stay unchanged.
            fixes[f] = (target["reply"], better, worse)
        pin = fingerprint(pair)
        if pin not in known:
            known.add(pin)
            signals.append(pair)
            allowed.add(f)

    for batch in batches:
        for row in batch:
            game = row["defence"]
            if game["family"] in fixes:
                row["defence"] = dict(game, verified_order=fixes[game["family"]])
    return dict(counts, reordered=len(fixes))


def ordered_roots(data, roots):
    """Use adjusted targets for fitting only, leaving teacher metrics unchanged."""
    if not any("verified_order" in game for game in data):
        return roots
    result = list(roots)
    i = 0
    for game in data:
        fix = game.get("verified_order")
        for frame in game["frames"]:
            if len((frame.get("search_target") or {}).get("visits", [])) <= 1:
                continue
            f, inputs, visits, inclusion = roots[i]
            require(f == game["family"], "Changed root order")
            if fix and frame["reply"] == fix[0]:
                _, good, bad = fix
                y = visits.copy()
                require(0 < y[good] < y[bad], "Changed outcome visit counts")
                y[good], y[bad] = y[bad], y[good]
                result[i] = f, inputs, y, inclusion
                fix = None
            i += 1
        require(not fix, "Unmatched outcome target")
    require(i == len(result), "Missing root")
    return result


def metrics(before, after):
    """Never reward a timeout. Compare gains and losses against the same parent."""
    require(len(before) == len(after), "Incomplete update checks")
    pairs = list(zip(before, after, strict=True))
    return dict(
        results=after,
        lost=sum(a == 0 and b != 0 for a, b in pairs),
        gained=sum(a > 0 and b == 0 for a, b in pairs),
        missing=after.count(-1),
        stars=sum(b if b >= 0 else 3 for b in after),
        triples=sum(b in (-1, 3) for b in after),
    )


async def choose(store, pool, parent, records, train, full, retry):
    """Use the same parent planner, attack opponents and step number in both trials."""
    cases = []
    for rec in records:
        card, actor, game = checked_game(store, parent, rec, train)
        score = panels.score(game)
        if score >= 0:
            cases.append((card, actor, score))
    before = [score for _, _, score in cases]
    evidence = dict(
        before=before,
        cases=fingerprint(cases),
        planner=parent["team"][4],
        scale=1.0,
    )

    async def play(student):
        require(
            student["parent"] == fingerprint(parent)
            and student["team"][4] == parent["team"][4]
            and student["team"][:2] == full["team"][:2]
            and student["samples"] == full["samples"]
            and student["comparisons"] == full["comparisons"],
            "Mismatched defence retry",
        )
        results = await asyncio.gather(
            *(
                pool.run(dict(card=c, mode="match"), actor + student["team"][2:])
                for c, actor, _ in cases
            )
        )
        return dict(
            metrics(before, [panels.score(row) for row in results]), team=student["team"][2:]
        )

    # No previously held position means no evidence for a smaller step.
    chosen = full
    if 0 in before:
        normal = evidence["full"] = await play(full)
        if normal["lost"]:
            reduced = await retry(RETRY_SCALE)
            small = evidence["retry"] = await play(reduced)
            # Restore a real hold without trading away net wins, timeout
            # coverage, stars or three-star concessions on this TRAIN block.
            if (
                small["lost"] < normal["lost"]
                and small["gained"] - small["lost"] >= normal["gained"] - normal["lost"]
                and all(small[k] <= normal[k] for k in ("missing", "stars", "triples"))
            ):
                chosen = reduced
                evidence["scale"] = RETRY_SCALE
    chosen["update_review"] = evidence
    return chosen
