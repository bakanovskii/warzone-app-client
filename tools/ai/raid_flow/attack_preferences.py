"""Reconstruct TRAIN opening preferences from paid games against distinct defences."""

from .store import fingerprint, require

RANKS = ("opening", "runner_up", "third", "fourth")


def _played(store, team, task):
    # The original job identity binds a result to the card, weights and exact
    # intervention. Never accept a score table sorted separately from its moves.
    signature = fingerprint(store.find("inputs"))
    key = fingerprint([signature, task, team])
    job = store.find("jobs/" + key)
    require(job and job["mode"] == task["mode"], "Missing opening evidence")
    return store.json(job["result"]), key


def opening_preference(card, seed, trial, panels, *, keep_stock=False):
    """Check a TRAIN proposal or a stock move saved from a harmful replacement.

    The first panel discovers the preference. Others try to falsify it on the
    same board. Evidence always lists [stock, trial]. IDs and supervised
    features put the independently supported action first.
    """
    require(type(keep_stock) is bool, "Invalid opening preference direction")
    require(card["split"] == "train" and trial in RANKS, "Expected a TRAIN opening")
    require(len(panels) >= 2, "Missing independent defender")
    ordinary = dict(mode="attack", card=card, seed=seed, dense_attack=True)
    alternative = dict(mode="match", card=card, attack_contest=trial)
    opponents = set()
    examples = []
    reference = None
    for team, stock, contest in panels:
        require(len(team) == 5 and team[:2] == panels[0][0][:2], "Attack changed")
        defender = fingerprint(team[2:])
        require(defender not in opponents, "Repeated defender")
        opponents.add(defender)
        control, a = _played(stock, team, ordinary)
        other, b = _played(contest, team, alternative)
        require(
            control["family"] == card["family"]
            and control["split"] == "train"
            and control["attack"] == fingerprint(team[:2])
            and control["roots"]
            and other["decisions"] == 1
            and not other["overrides"]
            and len(other["opening"]) == 4,
            "Unmatched opening or overridden action",
        )
        root = control["roots"][0]
        require(root["ply"] == 0 and root["chosen"] in root["ids"], "Missing stock action")
        anchor = root["inputs"][root["ids"].index(root["chosen"])]
        selected = other["opening"][RANKS.index(trial)]
        require(
            0 <= selected["id"] < root["legal"]
            and selected["id"] != root["chosen"]
            and len(selected["inputs"]) == len(anchor) == 116
            and (selected["terminal"] or selected["reply_visits"] > 0),
            "Expected two different opening actions with evaluated replies",
        )
        if selected["id"] in root["ids"]:
            require(
                root["inputs"][root["ids"].index(selected["id"])] == selected["inputs"],
                "Changed action features",
            )
        identity = fingerprint([root, other["opening"]])
        if reference is None:
            reference = identity
        require(reference == identity, "Opening depends on the defender")
        scores = []
        for game in (control, other):
            stars = game["stars"]
            require(
                game["stop"] == "terminal" and type(stars) is int and 0 <= stars <= 3,
                "Unsettled comparison",
            )
            scores.append(stars)
        examples.append(dict(defender=defender, jobs=[a, b], stars=scores))

    changes = [r["stars"][1] - r["stars"][0] for r in examples]
    if keep_stock:
        changes = [-change for change in changes]
    require(changes[0] > 0, "Discovery game did not improve")
    if min(changes) < 0:
        status = "conflict"
    elif max(changes[1:]) == 0:
        status = "unconfirmed"
    elif anchor == selected["inputs"]:
        status = "indistinguishable"
    else:
        status = "supported"
    row = dict(
        family=card["family"],
        card=fingerprint(card),
        attack=control["attack"],
        opening=reference,
        trial=trial,
        status=status,
        evidence=examples,
        ids=[selected["id"], root["chosen"]],
    )
    if keep_stock:
        row["keep_stock"] = True
        row["ids"].reverse()
    if status == "supported":
        # No visit counts here. Four and twelve are quotas imposed by the experiment.
        row["inputs"] = [anchor, selected["inputs"]] if keep_stock else [selected["inputs"], anchor]
    return row
