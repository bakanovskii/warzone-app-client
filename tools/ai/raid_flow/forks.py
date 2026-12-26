"""Bounded search over defensive commands with a fresh opponent reply at every fork.

The search's backed-up preferences in "pairs" are diagnostics. Only "labels"
contain comparisons with a free suffix verified by raid_continuations.
"""

import asyncio

from .. import raid_continuations
from .store import fingerprint

WINDOWS = ((0, 32), (32, 80), (80, raid_continuations.MAX_REPLY))


def fork_menu(frame):
    plan = frame.get("plan")
    if not plan or len(plan["offers"]) < 2:
        return None
    menu = {fingerprint(o["action"]): o["inputs"] for o in plan["offers"]}
    if len(menu) != len(plan["offers"]):
        raise ValueError("Duplicate plan action")
    if all(fingerprint(a) in menu for a in (plan["baseline"], frame["stock"])):
        return menu
    return None


def intervention(frame, *, outside_baseline=False):
    """Use a real compact option even when search and the plan agree."""
    plan = frame["plan"]
    stock = frame["stock"]
    if not outside_baseline and plan["baseline"] != stock:
        return "puct"
    options = [o for o in plan["offers"] if o["action"] not in (stock, plan["baseline"])]
    if not options:
        return None
    candidate = max(options, key=lambda o: (o["logit"], o.get("visits", 0)))
    return dict(offer=dict(stock=stock, action=candidate["action"]))


def fork_priority(frames, i, seed):
    pred = frames[i].get("attack_prediction")
    prev = frames[i - 1].get("attack_prediction") if i else None
    p = pred[0] if pred else None
    swing = abs(prev[0] - p) if prev and pred else 0
    risk = pred[3] if pred else 0
    swing3 = abs(prev[3] - risk) if prev and pred else 0
    score = (min(p, 1 - p) if pred else 0) + swing + 0.6 * (min(risk, 1 - risk) + swing3)
    return score, fingerprint([seed, i])


def window_choices(frames, family):
    """Spread first interventions over reachable windows, independent of final score."""
    ranked = []
    for lo, hi in WINDOWS:
        indices = [i for i in range(lo, min(len(frames), hi)) if fork_menu(frames[i])]
        if indices:
            ranked.append(
                sorted(indices, key=lambda i: fork_priority(frames, i, family), reverse=True)
            )
    if not ranked:
        return []
    # Each family has one stable window preference, even after a worker retry.
    offset = int(fingerprint(["defence-window", family]), 16) % len(ranked)
    return ranked[offset:] + ranked[:offset]


def _decision(parent, child, index):
    if min(len(parent), len(child)) <= index:
        raise ValueError("Fork ended before the decision")
    for a, b in zip(parent[:index], child[:index], strict=True):
        if not raid_continuations.same_prefix(a, b):
            raise ValueError("Fork prefix diverged")
    a, b = parent[index], child[index]
    if a["played"] != a["stock"] or any(a[k] != b[k] for k in ("attack", "stock")):
        raise ValueError("Different fork context")
    return a, b


def verified_route(family, root, evidence):
    """Retain the menu sequence leading to a verified one-command rescue.

    The earlier stock moves are context, never additional outcome labels.
    Without a complete prefix we cannot infer reachability from the final menu.
    """
    line = evidence["line"]
    if not line or len(line["pivots"]) != 1:
        return None
    pivot = line["pivots"][0]
    if pivot >= len(root) or any(root[i]["reply"] != i + 1 for i in range(pivot + 1)):
        raise ValueError("Incomplete route")
    matches = [
        r
        for r in evidence["labels"]
        if r["parent"] == 0
        and r["reply"] == pivot + 1
        and r["branch_digest"] == line["teacher"]["digest"]
        and r["prefer_forced"]
        and not r.get("heads_only")
        and r["better_stars"] == 0
    ]
    if len(matches) != 1:
        return None
    label = matches[0]
    menus = []
    for frame in root[:pivot]:
        if frame["legal"] == 1:
            continue
        offers = (frame.get("plan") or {}).get("offers", [])
        actions = [o["action"] for o in offers]
        if (
            actions.count(frame["stock"]) != 1
            or frame["stock"] != frame["played"]
            or max(offers, key=lambda t: t["logit"])["action"] != frame["stock"]
        ):
            return None
        menus.append(dict(menu=[o["inputs"] for o in offers], chosen=actions.index(frame["stock"])))
    return dict(family=family, reply=pivot + 1, branch_digest=label["branch_digest"], prefix=menus)


def deep_fork(family, rollout):
    search = _search(family)
    batch = next(search)
    while True:
        paths = [rollout(*request) for request in batch]
        try:
            batch = search.send(paths)
        except StopIteration as done:
            return done.value


async def parallel_fork(family, rollout):
    """Run independent leaves alongside the chain of dependent interventions."""
    running = set()

    def launch(request):
        task = asyncio.create_task(rollout(*request))
        running.add(task)
        return task

    search = _search(family, launch=launch)
    try:
        batch = next(search)
        while True:
            # A failed leaf must interrupt the chain even if its parent is
            # still running. Deliver successful results only in search order.
            while running.intersection(batch):
                done, _ = await asyncio.wait(running, return_when=asyncio.FIRST_COMPLETED)
                for task in done:
                    task.result()
                running.difference_update(done)
            try:
                batch = search.send([task.result() for task in batch])
            except StopIteration as done:
                return done.value
    finally:
        for task in running:
            task.cancel()
        await asyncio.gather(*running, return_exceptions=True)


def _search(family, *, launch=None):
    """Simulate at most nine paths, keeping only single-intervention teaching labels."""
    limit = raid_continuations.MAX_REPLY

    def play(steps, result):
        score, path = result
        if any(t["played"] != t["stock"] for t in path[len(steps) :]):
            raise ValueError("Forced continuation")
        return dict(steps=steps, result=score, path=path)

    def submit(request):
        return request if launch is None else launch(request)

    (result,) = yield [submit((["plan_trace"] * limit, None))]
    root = play([], result)
    root.update(parent=0, arm="stock", depth=0, usable=root["result"]["stars"] is not None)
    nodes = [root]

    def choices(node):
        path = node["path"]
        lo = len(node["steps"])
        return [i for i in range(lo, min(len(path), lo + 5)) if fork_menu(path[i])]

    def request(parent, i, arm, step=None):
        src = nodes[parent]
        prefix = src["steps"]
        if not len(prefix) <= i < limit:
            raise ValueError("Invalid fork depth")
        teacher = arm == "teacher"
        if step is None:
            step = "teacher_offer" if teacher else intervention(src["path"][i])
        steps = prefix + ["stock"] * (i - len(prefix)) + [step]
        # Only the following five menus can be children. Continue the game
        # to its normal cap, without exporting a full suffix for leaf nodes.
        extra = 0 if arm in ("wide", "teacher") else min(5, limit - len(steps))
        return steps + ["plan_trace"] * extra, i + 1 if teacher else None

    def child(parent, i, arm, request, result):
        src = nodes[parent]
        steps = request[0][: i + 1]
        step = steps[-1]
        node = play(steps, result)
        node.update(i=i, parent=parent, arm=arm, depth=src["depth"] + 1, usable=False)
        node["tail"] = len(request[0]) - len(steps)
        stock, branch = _decision(src["path"], node["path"], i)
        if step == "teacher_offer" and branch["played"] != stock["stock"]:
            if "teacher_index" not in branch:
                raise ValueError("Missing teacher action index")
            stock = raid_continuations.comparison_frame(stock, branch)
        elif "teacher_index" in branch:
            raise ValueError("Unexpected teacher action index")
        menu = fork_menu(stock)
        if not menu:
            raise ValueError("Missing stock menu")
        action = branch["played"]
        if step == "puct" and action != stock["plan"]["baseline"]:
            raise ValueError("Arena did not execute the search command")
        if isinstance(step, dict) and (
            step["offer"]["action"] != action or not branch.get("line_offered")
        ):
            raise ValueError("Arena did not execute the selected offer")
        if action == stock["stock"]:
            if node["result"] != src["result"]:
                raise ValueError("Identical commands changed the result")
        elif (
            src["usable"]
            and node["result"]["stars"] is not None
            and fingerprint(action) in menu
            and branch.get("line_offered", True)
        ):
            raid_continuations.check_course(stock, branch)
            node.update(
                usable=True, pair=(menu[fingerprint(action)], menu[fingerprint(stock["stock"])])
            )
        return node

    windows = window_choices(root["path"], family)
    if root["usable"] and windows:
        frames = root["path"]

        def disagreement(k):
            return frames[k]["plan"]["baseline"] != frames[k]["stock"]

        # Always include original wins. A teacher that gives wins away needs
        # to supply negative examples, even when another reply is available.
        i = next((k for k in windows[0] if disagreement(k)), windows[0][0])
        arm = "puct" if disagreement(i) else "offer"
        # Sample the same root alternatives on wins and losses. Conditioning
        # this budget on a loss suppresses every example of throwing a win away.
        # Only the later search for multi-command rescues depends on the outcome.
        wide = [(w[0], None) for w in windows[1:]]
        agree = next((k for k in windows[0] if k != i and not disagreement(k)), None)
        if agree is not None:
            wide.append((agree, None))
        other = intervention(frames[i], outside_baseline=True)
        if disagreement(i) and other:
            wide.append((i, other))
        taken = {i, *(k for k, _ in wide)}
        wide.extend((k, None) for w in windows for k in w if k not in taken)

        def sibling(parent, index, kind, step=None):
            req = request(parent, index, kind, step)
            return (parent, index, kind, req), submit(req)

        # The fourth sibling can only be chosen after the first intervention.
        # The teacher and two wide probes are independent of its outcome.
        first = request(0, i, arm)
        first_job = submit(first)
        siblings = [sibling(0, i, "teacher")]
        siblings.extend(sibling(0, index, "wide", step) for index, step in wide[:2])
        (primary,) = yield [first_job]
        nodes.append(child(0, i, arm, first, primary))
        if nodes[1]["usable"] and i + 1 in choices(nodes[1]):
            siblings.insert(1, sibling(1, i + 1, "counter"))
        elif len(wide) > 2:
            index, step = wide[2]
            siblings.append(sibling(0, index, "wide", step))

        # Reserve the original node indices. Only the counter can have
        # children. The synchronous arena still plays siblings in order.
        ready, leaves = [], []
        for args, job in siblings:
            group = ready if launch is None or args[0] == 1 else leaves
            group.append((len(nodes), args, job))
            nodes.append(None)

        def resolve(group):
            if group:
                results = yield [job for _, _, job in group]
                for (idx, args, _), result in zip(group, results, strict=True):
                    nodes[idx] = child(*args, result)

        yield from resolve(ready)
        if root["result"]["stars"]:
            for _ in range(3):
                eligible = []
                for j, node in enumerate(nodes[1:], 1):
                    if (
                        node is None
                        or not node["usable"]
                        or node["depth"] >= raid_continuations.MAX_DEPTH
                        or node["arm"] in ("wide", "teacher")
                        or node["result"]["stars"] == 0
                    ):
                        continue
                    used = {c["i"] for c in nodes[1:] if c is not None and c["parent"] == j}
                    index = next((k for k in choices(node) if k not in used), None)
                    if index is not None:
                        eligible.append((node["depth"], -node["result"]["stars"], -index, j))
                if not eligible:
                    break
                _, _, ix, parent = max(eligible)
                req = request(parent, -ix, "deep")
                (result,) = yield [submit(req)]
                nodes.append(child(parent, -ix, "deep", req, result))
        yield from resolve(leaves)

    def score(k):
        return (nodes[k]["result"]["stars"], nodes[k]["depth"], k)

    # Report differences between reachable endpoints separately from validated labels.
    pairs = []

    def back(k):
        best = k
        groups = {}
        for j, c in enumerate(nodes[1:], 1):
            if c["usable"] and c["parent"] == k:
                groups.setdefault(c["i"], []).append(j)
        for i, children in sorted(groups.items(), reverse=True):
            stay = best
            unique = {}
            for c in children:
                key = fingerprint(nodes[c]["path"][i]["played"])
                b = back(c)
                if key not in unique or score(b) < score(unique[key][1]):
                    unique[key] = (c, b)
            for c, b in unique.values():
                a = score(b)[0]
                z = score(stay)[0]
                best = min(best, b, key=score)
                x, y = nodes[c]["pair"]
                if a == z or x == y:
                    continue
                low, high = sorted([a, z])
                pairs.append(
                    dict(
                        family=family,
                        split="train",
                        reply=i + 1,
                        node=c,
                        stock_endpoint=stay,
                        forced_endpoint=b,
                        via_followup=b != c or stay != k,
                        prefer_forced=a < z,
                        x_better=x if a < z else y,
                        x_worse=y if a < z else x,
                        weight=(high - low) + 6 * (low == 0) + 2 * (high == 3),
                        better_stars=low,
                        worse_stars=high,
                    )
                )
        return best

    winner = back(0) if root["usable"] else None
    evidence = raid_continuations.extract(family, nodes, winner)
    for label in evidence["labels"]:
        origin = nodes[label["node"]]
        label["audit"] = dict(root_size=limit, step=origin["steps"][-1], tail_size=origin["tail"])
        if label["parent"] == 0 and label["better_stars"] == 0:
            i = origin["i"]
            original = root["path"][i]
            label["review"] = dict(
                attack=original["attack"],
                ordinary=original["played"],
                alternative=origin["path"][i]["played"],
                prefix=fingerprint(
                    [
                        [f[k] for k in ("attack", "played", "after", "line_course")]
                        for f in root["path"][:i]
                    ]
                ),
            )
    return dict(
        route=verified_route(family, root["path"], evidence),
        stock=root["result"],
        pairs=pairs,
        search=[
            {k: n[k] for k in ("steps", "result", "parent", "depth", "arm", "usable")}
            for n in nodes
        ],
        best=winner,
        **evidence,
    )
