"""Audit one local attack demonstration without adding it to a training split."""

import argparse
import hashlib
import json
import subprocess
import tempfile
from pathlib import Path

OFFSET = 16  # battle::OFFSET. Client orders use map cells, units use internal coordinates.
OTHER = {
    "FinishPvp",
    "Surrender",
    "Retreat",
    "PvpTimeout",
    "PvpDialogue",
    "RefillEnergy",
    "AdvanceDialogue",
}


def _kind(command, before):
    if isinstance(command, str):
        if command == "Start":
            return "start"
        if command in OTHER:
            return "other"
        if command == "Skip":
            return "free_skip" if before.get("maneuver") else "skip"
    elif isinstance(command, dict) and len(command) == 1:
        name, args = next(iter(command.items()))
        if name in ("Place", "Unplace", "Reposition"):
            return "placement"
        if name == "Move":
            if before.get("maneuver"):
                if args[0] != before["maneuver"]:
                    raise ValueError("Wrong unit for free maneuver")
                return "free_move"
            return "move"
        if name in ("Attack", "AttackAll", "AttackFrom"):
            return "fire"
    raise ValueError("Unknown desktop command")


def _probe(row, mission):
    # Let the engine resolve a group volley, an approach cell and unit indices.
    # A match here concerns the player's order. The reply uses another controller.
    after = row["after"]
    return dict(
        raid=0,
        base=0,
        validation=False,
        step=row["index"],
        mission=mission,
        position=row["before"],
        command=row["command"],
        observed=[[u["uid"], int(u["x"]), int(u["y"]), u["hp"]] for u in after["units"]],
    )


def _review(source, scripted, probes):
    digest = hashlib.sha256()
    previous = start = None
    decisions = []
    for i, line in enumerate(source):
        digest.update(line)
        row = json.loads(line)
        if (
            not line.endswith(b"\n")
            or row["format"] != "warzone-attack-demo-v1"
            or row["index"] != i
        ):
            raise ValueError(f"Broken record at index {i}")
        if row["scripted"] is not scripted:
            raise ValueError("Unexpected source. Use --scripted only for automated tests")
        before, after = row["before"], row["after"]
        if previous is not None and previous != before:
            raise ValueError(f"Discontinuous board at index {i}")
        previous = after
        if before["result"] is not None or any(
            b["mission"] != "online_raid" or "lab_played" in b for b in (before, after)
        ):
            raise ValueError(f"Expected a live training raid at index {i}")
        kind = _kind(row["command"], before)
        cost = after["energy"] - before["energy"]
        if row["kind"] != kind or row["energy_delta"] != cost:
            raise ValueError(f"Incorrect order metadata at index {i}")
        if kind == "other":
            continue
        if kind in ("placement", "start"):
            if start or before["phase"] != "placement" or cost:
                raise ValueError("Deployment outside placement")
            if kind == "start":
                if after["phase"] != "battle" or row["mission"]["mission"] != before["mission"]:
                    raise ValueError("Unexpected battle start")
                start = row
            continue
        if not start or before["phase"] != "battle" or cost != int(not kind.startswith("free_")):
            raise ValueError(f"Unexpected combat order or cost at index {i}")
        decisions.append(dict(index=i, kind=kind, command=row["command"], energy_delta=cost))
        if probes is not None:
            probes.write(json.dumps(_probe(row, start["mission"])).encode() + b"\n")
    if start is None:
        raise ValueError("Missing confirmed deployment")
    deployment = [
        dict(uid=u["uid"], type_id=u["id"], cell=[int(u["x"]) - OFFSET, int(u["y"]) - OFFSET])
        for u in start["before"]["units"]
        if u["own"]
    ]
    if not deployment:
        raise ValueError("Empty deployment")
    return dict(
        sha256=digest.hexdigest(),
        scripted=scripted,
        scenario=start["scenario"],
        simulations=start["simulations"],
        deployment=deployment,
        decisions=decisions,
        result=previous["result"],
    )


def _attach(decisions, lines):
    for order, line in zip(decisions, lines, strict=True):
        reply = json.loads(line)
        if (reply["raid"], reply["base"], reply["step"]) != (0, 0, order["index"]):
            raise ValueError("Unmatched order in native audit")
        result = reply["result"]
        if result["accepted"] is not True:
            raise ValueError(f"Engine rejected order {order['index']}")
        order["available"] = result["available"]
        order["equivalent"] = result["equivalent"]
        order["same_after_reply"] = result["native_match"]


def review(source, *, scripted=False, arena=None):
    if arena is None:
        return _review(source, scripted, None)
    with tempfile.TemporaryFile() as probes:
        data = _review(source, scripted, probes)
        if data["decisions"]:
            probes.seek(0)
            run = subprocess.run(
                [
                    arena,
                    "--raid-action-parity",
                    "assets/pack",
                    "training/matchups/value.json",
                    "training/matchups/policy.json",
                ],
                check=True,
                stdin=probes,
                stdout=subprocess.PIPE,
                timeout=120,
            )
            _attach(data["decisions"], run.stdout.splitlines())
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("orders", type=Path)
    parser.add_argument("--scripted", action="store_true", help="Require a scripted test log")
    parser.add_argument("--arena", type=Path, help="Check orders against the native action set")
    args = parser.parse_args()
    with args.orders.open("rb") as source:
        result = review(source, scripted=args.scripted, arena=args.arena)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
