"""Collect private review candidates from completed TRAIN planner phases.

Run python3 -B -m tools.ai.raid_second_chance RUN OUTPUT [--cards CARDS].
The source must retain split fork jobs. The bank indexes the original immutable
objects, without copying profiles, decks or weights. A changed winner against a
fixed opponent does not establish a forced win against all legal replies.
"""

import argparse
import gzip
import json
from collections import Counter
from pathlib import Path

from . import raid_continuations as lines
from .raid_flow.decks import check_card
from .raid_flow.store import FILES, Store, digest, encode, fingerprint, require, write_once


def train_cards(cards, registry, phase):
    """Read only the two training decks that supplied this phase's fresh panel."""
    result = set()
    for block in (2 * phase - 1, 2 * phase):
        tag = f"train{block}"
        if block == 2 * phase and tag not in registry:
            continue
        meta = (cards / f"{tag}.json").read_bytes()
        require(digest(meta) == registry[tag], "Changed TRAIN schedule")
        spec = json.loads(meta)
        require(spec["split"] == "train", "Unexpected deck split")
        raw = (cards / f"{tag}.gz").read_bytes()
        require(digest(raw) == spec["sha256"], "Changed TRAIN deck")
        for line, family in zip(gzip.decompress(raw).splitlines(), spec["families"], strict=True):
            card = json.loads(line)
            check_card(card, "train")
            require(card["family"] == family, "Changed TRAIN family")
            result.add(fingerprint(card))
    return result


def command(action):
    """Allow only combat indices and board coordinates to leave the archive."""
    if action in ("hold", "finish"):
        return action
    require(type(action) is dict and len(action) == 1, "Invalid action")
    kind, args = next(iter(action.items()))
    keys = {
        "shot": {"actor", "target"},
        "move": {"actor", "cell"},
        "charge": {"actor", "target", "cell"},
    }
    require(
        kind in keys and type(args) is dict and args.keys() == keys[kind], "Invalid action fields"
    )
    for k in keys[kind] - {"cell"}:
        require(type(args[k]) is int and args[k] >= 0, "Invalid unit index")
    if "cell" in args:
        cell = args["cell"]
        require(
            type(cell) is list and len(cell) == 2 and all(type(i) is int for i in cell),
            "Invalid cell",
        )
    return action


def requests(row, root):
    reply = row["reply"]
    audit = row.get("audit")
    if audit is not None:
        yield audit["step"], audit["tail_size"]
        return
    # In early runs leaves had no extra trace, other nodes kept up to five replies.
    menu = root["plan"]["offers"]
    idx = row["positive"] if row["prefer_forced"] else row["negative"]
    picked = menu[idx]["action"]
    step = (
        "puct"
        if picked == root["plan"]["baseline"]
        else dict(offer=dict(stock=root["stock"], action=picked))
    )
    for extra in sorted({min(5, 40 - reply), 0}, reverse=True):
        yield step, extra
    yield "teacher", 0


def branch(store, signature, card, team, steps, teacher=None):
    task = dict(mode="branch", card=card, steps=steps, teacher=teacher)
    key = fingerprint([signature, task, team])
    job = store.find(f"jobs/{key}")
    if not job:
        return None
    require(job["mode"] == "branch", "Wrong job mode")
    outcome, path = store.json(job["result"])
    require(
        len(path) <= len(steps)
        and all(f["reply"] == i and "line_course" in f for i, f in enumerate(path, 1)),
        "Incomplete branch history",
    )
    return key, outcome, path


def verify(store, signature, card, team, baseline, row):
    """Reconstruct evidence using task identities and recompute the native label."""
    reply = row["reply"]
    size = row.get("audit", {}).get("root_size", 40)
    require(
        type(reply) is type(size) is int and 1 <= reply <= size <= lines.MAX_REPLY, "Invalid pivot"
    )
    root = branch(store, signature, card, team, ["plan_trace"] * size)
    require(root is not None, "Missing root trace. Enable split_forks when training.")
    root_key, before, a = root
    require(
        before == baseline and len(a) >= reply and all(f["stock"] == f["played"] for f in a),
        "Changed stock trajectory",
    )
    i = reply - 1
    for step, tail in requests(row, a[i]):
        require(type(tail) is int and 0 <= tail <= min(5, size - reply), "Invalid branch tail")
        teacher = step in ("teacher", "teacher_offer")
        require(
            (teacher and not tail)
            or step == "puct"
            or (type(step) is dict and set(step) == {"offer"}),
            "Unexpected intervention",
        )
        steps = ["stock"] * i + [step] + ["plan_trace"] * tail
        run = branch(store, signature, card, team, steps, reply if teacher else None)
        if run and run[1]["digest"] == row["branch_digest"]:
            break
    else:
        raise ValueError("Missing intervention trace")
    key, after, b = run
    require(
        len(b) >= reply and all(lines.same_prefix(x, y) for x, y in zip(a[:i], b[:i], strict=True)),
        "Fork history mismatch",
    )
    require(all(f["played"] == f["stock"] for f in b[reply:]), "Forced continuation")
    require(("teacher_index" in b[i]) == (step == "teacher_offer"), "Wrong teacher provenance")
    if step == "puct":
        require(b[i]["played"] == a[i]["plan"]["baseline"], "Wrong search command")
    elif isinstance(step, dict):
        require(
            step == {"offer": dict(stock=a[i]["stock"], action=b[i]["played"])}, "Different offer"
        )
    checked = lines._label(card["family"], a[i], b[i], before, after)
    require(
        checked is not None and all(row[k] == v for k, v in checked.items()),
        "Label disagrees with archived fork",
    )
    for outcome in (before, after):
        # Native command digests share the store's SHA-256 representation.
        store.object_path(outcome["digest"])
    return dict(
        reply=reply,
        prefix=fingerprint(
            [[x["attack"], x["played"], x["after"], x["line_course"]] for x in a[:i]]
        ),
        attack=command(a[i]["attack"]),
        ordinary=dict(
            job=root_key,
            command=command(a[i]["played"]),
            stars=before["stars"],
            digest=before["digest"],
        ),
        alternative=dict(
            job=key, command=command(b[i]["played"]), stars=after["stars"], digest=after["digest"]
        ),
    )


def collect(run, output, *, cards=None, first=1, last=None):
    store = Store(run)
    output = Path(output).resolve()
    cards = Path(cards).resolve() if cards else store.path.parent / "cards"
    require(
        not output.is_relative_to(store.path) and not output.is_relative_to(cards),
        "Bank must be outside training data",
    )
    protocol = store.find("protocol")
    require(protocol is not None, "Missing run protocol")
    signature = protocol["signature"]
    store.object_path(signature)
    if last is None:
        last = max(
            (int(p.stem) for p in (store.path / "plans").glob("*.json") if p.stem.isdigit()),
            default=0,
        )
    require(1 <= first <= last, "No completed phases in range")
    counts = Counter()
    seen = set()
    weights = set()
    cases = []
    for phase in range(first, last + 1):
        p = store.find(f"plans/{phase}")
        require(p is not None and type(p["version"]) is int, "Missing planner phase")
        student = store.find(f"students/{p['version']}")
        require(
            student and student["version"] == p["version"] and fingerprint(student) == p["parent"],
            "Changed planner parent",
        )
        accepted = train_cards(cards, protocol["registry"], phase)
        panel = store.json(p["panel"])
        require(all(t["card"]["split"] == "train" for t in panel), "Non-TRAIN panel")
        starts = {t["card"]["family"]: t for t in panel}
        require(len(starts) == len(panel), "Repeated start")
        baseline = store.json(p["baseline"])
        for row in store.json(p["direct"]):
            require(
                row["source"] == "direct"
                and row["verified"] is True
                and row["split"] == "train"
                and row["via_followup"] is False,
                "Unverified TRAIN comparison",
            )
            if row["parent"] != 0 or row["better_stars"] != 0:
                continue
            t = starts[row["family"]]
            card = t["card"]
            card_hash = fingerprint(card)
            require(card_hash in accepted, "Unregistered TRAIN start")
            team = t["actor"] + student["team"][2:]
            require(len(team) == len(FILES), "Missing checkpoint")
            for key in team:
                if key not in weights:
                    store.get(key)
                    weights.add(key)
            evidence = verify(store, signature, card, team, baseline[row["family"]], row)
            if "review" in row:
                require(
                    row["review"]
                    == dict(
                        attack=evidence["attack"],
                        ordinary=evidence["ordinary"]["command"],
                        alternative=evidence["alternative"]["command"],
                        prefix=evidence["prefix"],
                    ),
                    "Changed review commands",
                )
            identity = (card_hash, tuple(team), row["stock_digest"], row["branch_digest"])
            if identity in seen:
                continue
            seen.add(identity)
            kind = "rescue" if row["prefer_forced"] else "lost_win"
            counts[kind] += 1
            cases.append(
                encode(
                    dict(
                        phase=phase,
                        version=p["version"],
                        signature=signature,
                        panel=p["panel"],
                        start=card_hash,
                        weights=dict(zip(FILES, team, strict=True)),
                        kind=kind,
                        **evidence,
                    )
                )
                + b"\n"
            )
    data = b"".join(cases)
    report = dict(
        status="review_only",
        split="train",
        signature=signature,
        first=first,
        last=last,
        count=len(cases),
        kinds=dict(counts),
        starts=len({k[0] for k in seen}),
        sha256=digest(data),
    )
    write_once(output / "candidates.jsonl", data)
    write_once(output / "summary.json", encode(report) + b"\n")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cards", type=Path)
    parser.add_argument("--first", type=int, default=1)
    parser.add_argument("--last", type=int)
    print(json.dumps(collect(**vars(parser.parse_args()))))


if __name__ == "__main__":
    main()
