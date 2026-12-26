"""Transfer TRAIN positions at a series boundary, without granting tournament rights."""

import fcntl
import io
import json
import math

from .decks import MANEUVER_AFTER_SHOT, check_card, geometry
from .store import Store, fingerprint, require

PLAN_WINDOW = 6


def _check_optimizer(raw, team, offset):
    import torch

    state = torch.load(io.BytesIO(raw), map_location="cpu", weights_only=True)
    require(
        state["weights"] == team[:4]
        and "control" not in state
        and all(
            state[side]["steps"] == state[side]["value_steps"] == offset * 16
            for side in ("attack", "defence")
        ),
        "Wrong research optimizer or age",
    )


def research_registry(root, spec, original):
    """Keep the original assignments immutable. Extend only the skip list for TRAIN."""
    if "research_exclusions" not in spec:
        return original
    path = root / "research-exclusions.json"
    require(path.is_file(), "Missing research exclusions")
    extended = json.loads(path.read_bytes())
    require(
        isinstance(extended, dict)
        and fingerprint(extended) == spec["research_exclusions"]
        and original.items() <= extended.items()
        and all(
            family
            and isinstance(value, list)
            and len(value) == 2
            and isinstance(value[0], str)
            and value[0]
            and value[1] == "train"
            for family, value in extended.items()
            if family not in original
        )
        and len({g for g, _ in extended.values()}) == len(extended),
        "Changed or incomplete research exclusions",
    )
    return extended


def bootstrap(store, decks, root, spec, *, migration=None, initial=None, roster=None, options=None):
    """Keep legacy TRAIN seeds distinct from mixed research and vehicle migration."""
    fields = {"path", "version", "checkpoint", "exclusions"}
    if migration is not None:
        fields.add("protocol")
    elif isinstance(spec, dict) and "research_exclusions" in spec:
        fields.update(("protocol", "research_exclusions"))
    require(
        isinstance(spec, dict)
        and set(spec) == fields
        and isinstance(spec["path"], str)
        and spec["path"].strip()
        and type(spec["version"]) is int
        and spec["version"] > 0,
        "Invalid bootstrap_student",
    )
    source = Store(root / spec["path"])
    mixed = "research_exclusions" in spec
    if migration is None and not mixed:
        return _bootstrap(store, decks, source, spec, None, None)

    # Never close the old series, nominate an incomplete student or race its writer.
    lock = source.path / "lock"
    require(
        decks.balance == MANEUVER_AFTER_SHOT and source.path != store.path,
        "Expected a separate guarded vehicle journal",
    )
    if mixed:
        protocol = source.find("protocol")
        require(
            isinstance(protocol, dict)
            and fingerprint(protocol) == spec["protocol"]
            and initial is not None
            and roster is not None
            and all(isinstance(group, list) and group for group in roster)
            and (protocol.get("controls"), protocol.get("actors")) == roster
            and protocol.get("audit_defence") is False
            and isinstance(options, dict)
            and protocol.get("options") == options
            and protocol.get("balance", decks.balance) == decks.balance,
            "Changed research protocol, opponents, rules or training options",
        )
        # A completed research branch can be a lockless, write-once journal.
        # The exact protocol, chain tip and original registry are pinned below.
        if not lock.exists():
            return _bootstrap(store, decks, source, spec, None, initial, root=root)
    require(lock.is_file(), "Expected an interrupted vehicle series in a separate journal")
    with lock.open("rb") as handle:
        fcntl.flock(handle, fcntl.LOCK_SH | fcntl.LOCK_NB)
        return _bootstrap(store, decks, source, spec, migration, initial, root=root)


def _interrupted_champion(source, spec, initial, exclusions):
    protocol = source.find("protocol")
    require(
        isinstance(protocol, dict)
        and fingerprint(protocol) == spec["protocol"]
        and isinstance(protocol.get("initial"), list)
        and len(protocol["initial"]) == 5
        and (initial is None or protocol["initial"] == initial),
        "Changed interrupted protocol or champion",
    )
    # check_lineage only inspects the requested prefix. An interrupted series
    # must resume at its tip, even if a later record appears after a gap.
    files = list((source.path / "students").glob("*.json"))
    require(
        len(files) == spec["version"] + 1
        and {p.name for p in files} == {f"{i}.json" for i in range(len(files))},
        "Unexpected interrupted student history",
    )
    require(
        all(
            family
            and isinstance(value, list)
            and len(value) == 2
            and isinstance(value[0], str)
            and value[0]
            and value[1] in ("train", "tune", "valid")
            for family, value in exclusions.items()
        )
        and {split for _, split in exclusions.values()} == {"train", "tune", "valid"}
        and len({g for g, _ in exclusions.values()}) == len(exclusions),
        "Incomplete or repeated interrupted layout registry",
    )
    return protocol["initial"]


def _bootstrap(store, decks, source, spec, migration, initial, *, root=None):
    from .engine import check_lineage

    require(
        not any(
            (source.path / name).exists()
            for name in ("closed.json", "frozen.json", "final.json", "confirmed", "control")
        ),
        "Use continue_from for a tournament predecessor",
    )
    exclusions = source.find("exclusions")
    require(
        isinstance(exclusions, dict)
        and exclusions
        and fingerprint(exclusions) == spec["exclusions"],
        "Unbound research TRAIN registry",
    )
    mixed = "research_exclusions" in spec
    champion = None
    if migration is not None or mixed:
        champion = _interrupted_champion(source, spec, initial, exclusions)
    else:
        require(
            all(split == "train" for _, split in exclusions.values()),
            "Unbound research TRAIN registry",
        )
    zero = source.find("students/0")
    require(zero and zero["version"] == 0, "Missing research origin")
    last = check_lineage(source, zero, spec["version"], guarded=True)
    require(
        last["version"] == spec["version"]
        and fingerprint(last) == spec["checkpoint"]
        and len(last["team"]) == 5
        and type(last["offset"]) is int
        and last["offset"] >= 0
        and (champion is None or last["offset"] == zero.get("offset"))
        and last["adam"]
        and "control" not in last["updates"]["defence"],
        "Unbound research student",
    )
    registry = research_registry(root, spec, exclusions)
    layouts = {g for g, _ in registry.values()}
    require(
        all(f not in registry and g not in layouts for f, (g, _) in decks.identities.items()),
        "Research training card reused",
    )
    offset = last["offset"] + last["version"]
    _check_optimizer(source.get(last["adam"]), last["team"], offset)
    for key in [*last["team"], last["adam"]]:
        require(store.put(source.get(key)) == key, "Changed research weights")
    if champion is not None:
        for key in champion:
            require(store.put(source.get(key)) == key, "Changed interrupted champion")
    if migration is None:
        # A newly excluded map cannot make a previously unregistered example
        # eligible for replay. Only original TRAIN assignments authorize memory.
        if mixed:
            # Older research protocols have no balance field. Require evidence
            # and check the rules on every inherited card inside inherit().
            require(source.json(last["memory"]), "No research deployments to verify rules")
        seed = inherit(store, decks, source, exclusions, last)
    else:
        from . import vehicle_transfer

        seed = vehicle_transfer.transfer(store, decks, source, exclusions, last, *migration)
    if champion is not None:
        seed["confirmed"] = champion
    store.record("exclusions", registry | decks.identities)
    return dict(
        seed, team=last["team"], adam=last["adam"], offset=offset, origin=spec["checkpoint"]
    )


def inherit(store, decks, previous, exclusions, last):
    """Reanalyse old maps with fresh actors. Never reuse their trajectory targets."""
    version = last["version"]
    memory = previous.json(last["memory"])
    cards = {}
    rebased = []
    for row in memory:
        f = row["family"]
        card = previous.json(row["card"])
        check_card(card, "train", balance=getattr(decks, "balance", None))
        require(
            card["family"] == f
            and exclusions.get(f) == [geometry(card["position"]), "train"]
            and f not in decks.identities
            and f not in cards
            and type(row["last"]) is int
            and row["last"] <= version
            and type(row["visits"]) is int
            and row["visits"] >= 0
            and math.isfinite(row["difficulty"]),
            "Invalid inherited training card",
        )
        cards[f] = row["card"]
        require(store.put(previous.get(row["card"])) == row["card"], "Changed replay card")
        rebased.append(dict(row, last=row["last"] - version))

    # Follow committed ancestors only. A speculative fork may already have
    # finished after the deadline, without ever reaching a learner checkpoint.
    history = []
    student = last
    while student["version"] and len(history) < PLAN_WINDOW:
        i = student["version"]
        if student["feedback"] != fingerprint(None):
            phase = previous.find(f"plans/{(i + 1) // 2}")
            require(phase and fingerprint(phase) == student["feedback"], "Unbound planner history")
            saved = {k: phase[k] for k in ("direct", "challenges", "recent", "pending")}
            if phase.get("reviewed"):
                saved["reviewed"] = phase["reviewed"]
            history.append(saved)
        parent = previous.find(f"students/{i - 1}")
        require(
            parent and parent["version"] == i - 1 and fingerprint(parent) == student["parent"],
            "Broken replay ancestry",
        )
        student = parent
    history.reverse()
    if not student["version"]:
        history = (student.get("rehearsal", []) + history)[-PLAN_WINDOW:]

    for phase in history:
        key = phase["direct"]
        require(
            all(
                row["family"] in cards
                and row["source"] == "direct"
                and row["split"] == "train"
                and row["verified"]
                and not row["via_followup"]
                for row in previous.json(key)
            ),
            "Invalid inherited comparison",
        )
        require(store.put(previous.get(key)) == key, "Changed comparison bank")
    due = {key for phase in history for key in phase["challenges"]}
    if history:
        due.update(history[-1]["pending"])
    for key in sorted(due):
        challenge = previous.json(key)
        card = challenge["card"]
        require(
            card["family"] in cards
            and card == previous.json(cards[card["family"]])
            and len(challenge["actor"]) == 2,
            "Wrong inherited challenge",
        )
        for ref in [key, *challenge["actor"]]:
            require(store.put(previous.get(ref)) == ref, "Changed challenge")
    result = dict(memory=store.put_json(rebased), rehearsal=history)
    if "safety" in last:
        from . import defence_guard

        safety = last["safety"]
        defence_guard.validate(previous, safety, memory)
        anchors = safety["wins"] + safety.get("limits", [])
        refs = set(safety["defence"] + anchors)
        if safety["residual"]:
            refs.add(safety["residual"])
        for key in anchors:
            refs.update(previous.json(key)["actor"])
        for key in refs:
            require(store.put(previous.get(key)) == key, "Changed playing checkpoint")
        result["safety"] = safety
    if last.get("guard_replay") and last.get("guard_check"):
        # A watch bit cannot recover the attacker that the student actually
        # held against. Reopen this panel only for sampling and the audit of
        # pending rescues. The next batch still needs fresh simulations.
        check = previous.json(last["guard_check"])
        panel = previous.json(check["panel"])
        require(
            check["core"] == last["team"][2:]
            and check["baseline"]["identity"]
            == fingerprint([panel, check["incumbent"], check["core"]]),
            "Unbound inherited guard",
        )
        refs = {last["guard_check"], check["panel"]}
        for entry in panel:
            card = entry["card"]
            require(
                card["family"] in cards
                and card == previous.json(cards[card["family"]])
                and len(entry["actor"]) == 2,
                "Invalid inherited guard opponent",
            )
            refs.update(entry["actor"])
        for proof in check.get("guard_replay", {}).get("checks", []):
            if proof["status"] == "verified":
                refs.add(proof["label"])
        for key in refs:
            require(store.put(previous.get(key)) == key, "Changed inherited guard")
        result["guard_check"] = last["guard_check"]
    elif last.get("guard_replay") and version % 2:
        from .sampling import inherit_holds

        result.update(inherit_holds(store, previous, last, memory))
    if last.get("execution_queue"):
        from .guard_replay import pending_audits

        for item, entry, _ in pending_audits(previous, last, cards):
            card = entry["card"]
            require(card == previous.json(cards[card["family"]]), "Changed execution audit card")
            for key in [item["entry"], item["label"], *entry["actor"]]:
                require(store.put(previous.get(key)) == key, "Changed execution audit")
        result["execution_queue"] = last["execution_queue"]
    scheduled = last.get("scheduled_wins", [])
    for row in scheduled:
        require(
            type(row["age"]) is int and 0 <= row["age"] <= last["offset"] + version,
            "Invalid win age",
        )
    if scheduled:
        result["scheduled_wins"] = scheduled
    for keys in (last.get("win_review", []), [row["entry"] for row in scheduled]):
        seen = set()
        for key in keys:
            entry = previous.json(key)
            family = entry["card"]["family"]
            require(
                family in cards
                and family not in seen
                and entry["card"] == previous.json(cards[family])
                and len(entry["actor"]) == 2,
                "Wrong inherited win review",
            )
            seen.add(family)
            for ref in [key, *entry["actor"]]:
                require(store.put(previous.get(ref)) == ref, "Changed win review")
    if last.get("win_review"):
        result["win_review"] = last["win_review"]
    if last.get("next_pairs"):
        pending = last["next_pairs"]
        key = pending["pairs"]
        require(
            pending["defence"] == last["team"][2:]
            and all(r["family"] in cards for r in previous.json(key))
            and store.put(previous.get(key)) == key,
            "Mismatched pending rescue",
        )
        result["next_pairs"] = pending
    decks.train.update(cards)
    return result
