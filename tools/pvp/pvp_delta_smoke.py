#!/usr/bin/env python3
"""Compare delta replies with authoritative snapshots on a disposable local PvP test service."""

import argparse
import copy
import json
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request

from pvp_smoke import expire_fixture_presence, login, origin, request, require_test_database


def patch(value, change, *, preserve=False):
    kind = change["kind"]
    if kind == "set":
        return copy.deepcopy(change["value"])
    if kind == "object":
        if preserve:
            value = value.copy()
        for key in change["remove"]:
            del value[key]
        for key, child in change["set"].items():
            value[key] = patch(value.get(key), child, preserve=preserve)
        return value
    assert kind == "array" and len(value) == change["before"]
    length = change["length"]
    value = value[:length] + [None] * max(0, length - len(value))
    for index, child in change["set"].items():
        value[int(index)] = patch(value[int(index)], child, preserve=preserve)
    return value


def apply(state, change):
    result = copy.deepcopy(state)
    assert state["seed_sha256"] == change["seed_sha256"]
    for key in ("revision", "camera", "selected", "last_action_time"):
        result[key] = change[key]
    for field in ("resources", "inventory", "entities"):
        delta = change.get(field, {})
        for key in delta.get("remove", []):
            del result[field][key]
        for key, value in delta.get("set", {}).items():
            result[field][key] = (
                patch(result[field].get(key), value) if field == "entities" else value
            )
    if "actions" in change:
        delta = change["actions"]
        assert len(result["actions"]) == delta["before"]
        if delta.get("archived"):
            archived = dict(delta["archived"])
            assert len(archived) == len(delta["archived"])
            for index, sequence in archived.items():
                assert result["actions"][index]["sequence"] == sequence
            result["actions"] = [a for i, a in enumerate(result["actions"]) if i not in archived]
        result["actions"] = result["actions"][: delta["length"]]
        for index, action in delta.get("set", {}).items():
            result["actions"][int(index)] = action
        result["actions"].extend(delta.get("append", []))
    for field in ("systems", "mission"):
        if field in change:
            value = patch(result.get(field), change[field])
            if value is None:
                result.pop(field, None)
            else:
                result[field] = value
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", type=origin, required=True)
    parser.add_argument("--db", help="Make test opponents available in the local test database")
    parser.add_argument("--out", type=Path, default=Path(".local/review/delta/api.json"))
    parser.add_argument(
        "--draft",
        action="store_true",
        help="Submit each PvP and campaign deployment as one command.",
    )
    args = parser.parse_args()
    if args.db:
        require_test_database(args.db)
    api = args.origin + "/api/pvp"
    viewer = login(api, "alpha")
    other = login(api, "bravo")
    request(other, api + "/profile")
    current = request(viewer, api + "/profile")
    measurements = []

    def action(operation, label=None, expected=200, **extra):
        nonlocal current
        body = {"revision": current["revision"], "operation": operation, "delta": 2, **extra}
        started = time.perf_counter()
        try:
            response = viewer.open(
                Request(
                    api + "/profile/action",
                    data=json.dumps(body).encode(),
                    headers={"Content-Type": "application/json"},
                ),
                timeout=15,
            )
        except HTTPError as error:
            if error.code != expected:
                raise RuntimeError(error.read().decode()) from error
            return None
        with response:
            raw = response.read()
            server_timing = {
                key: float(value)
                for part in response.headers.get("Server-Timing", "").split(", ")
                if ";dur=" in part
                for key, value in [part.split(";dur=", 1)]
            }
        assert expected == 200
        elapsed = (time.perf_counter() - started) * 1000
        reply = json.loads(raw)
        assert reply["protocol"] == 2 and "state" not in reply
        assert reply["from_revision"] == current["revision"]
        state = apply(current["state"], reply["delta"])
        with viewer.open(api + "/profile", timeout=15) as response:
            snapshot_raw = response.read()
        snapshot = json.loads(snapshot_raw)
        assert state == snapshot["state"], label or operation
        assert reply["revision"] == snapshot["revision"]
        current = {**reply, "state": state}
        if label:
            measurements.append(
                {
                    "operation": label,
                    "bytes": len(raw),
                    "snapshot_bytes": len(snapshot_raw),
                    "http_ms": elapsed,
                    "server_ms": server_timing,
                    "revision": reply["revision"],
                }
            )
        return current

    action("PvpStatus", "status")
    action({"ToggleAudio": "playSound"}, "settings")
    board = action("LeagueStandings", "standings")
    target = next(row for row in board["standings"] if not row["own"])
    visit = action({"VisitBase": target["base_code"]}, "visit")
    assert visit["visit"]["name"] == target["name"]
    entity = next(e for e in current["state"]["entities"].values() if e["type"] == 1003)
    edit = {
        "uid": entity["uid"],
        "x": entity["x"] - 16,
        "y": entity["y"] - 16,
        "direction": 0x100000 if entity["direction"] != 0x100000 else 0x200000,
        "rotation_only": True,
    }
    action({"Layout": edit}, "rotate")
    before = current["revision"]
    action({"ToggleAudio": "playSound"}, expected=400, delta=1)
    action({"ToggleAudio": "playSound"}, expected=409, revision=before - 1)
    assert request(viewer, api + "/profile")["revision"] == before
    # The previous wire format remains available to installed old clients.
    legacy = request(
        viewer,
        api + "/profile/action",
        {"revision": current["revision"], "operation": "PvpStatus"},
    )
    assert "state" in legacy and "delta" not in legacy
    assert legacy["state"] == current["state"]
    if args.db:
        # Earlier smoke tests may have left every candidate online.
        expire_fixture_presence(args.db, ("bravo",))
    battle = action("FindOpponent", "find_opponent")
    mission = battle["raid"]
    water = {(x - 16, y - 16) for x, y, kind in mission["map_data"] if kind == 7000}
    blocked = {(e["x"], e["y"]) for e in mission["obstacles"]}
    unit = battle["state"]["mission"]["battle"]["roster"][0]["type_id"]
    cell = None
    for zone in mission["zones"]:
        if cell is not None:
            break
        for x in range(zone["x"], zone["x"] + zone["w"]):
            for y in range(zone["y"], zone["y"] + zone["h"]):
                if (x, y) not in water and (x, y) not in blocked:
                    cell = [x, y]
                    break
            if cell is not None:
                break
    assert cell is not None
    if args.draft:
        command_id = "1" * 32
        revision = current["revision"]
        action({"StartRaid": [{"Place": [[200, 200], unit]}]}, expected=400)
        action({"StartRaid": [{"Place": [cell, unit]}]}, "start_battle", command_id=command_id)
        started = current["revision"]
        retry = request(
            viewer,
            api + "/profile/action",
            {
                "revision": revision,
                "delta": 2,
                "command_id": command_id,
                "operation": {"StartRaid": [{"Place": [cell, unit]}]},
            },
        )
        assert retry["revision"] == started
        assert request(viewer, api + "/profile")["revision"] == started
        request(
            viewer,
            api + "/profile/action",
            {
                "revision": revision,
                "delta": 2,
                "command_id": command_id,
                "operation": {"Mission": "Skip"},
            },
            expected=400,
        )
    else:
        action({"Mission": {"Place": [cell, unit]}}, "deploy")
        action({"Mission": "Start"}, "start_battle")
    action({"Mission": "Skip"}, "battle_turn")
    action({"Mission": "Retreat"}, "return_to_base")
    assert current["state"].get("mission") is None
    action("DefenceHistory", "defence_history")
    other_state = request(other, api + "/profile?playing=true")
    for operation in ("PvpStatus", "FriendsList", "LeagueStandings"):
        reply = request(
            other,
            api + "/profile/action",
            {"revision": other_state["revision"], "operation": operation, "delta": 2},
        )
        assert reply["protocol"] == 2 and not reply["changed"]
        assert reply["revision"] == other_state["revision"]
        assert (
            apply(other_state["state"], reply["delta"]) == request(other, api + "/profile")["state"]
        )
        if operation == "FriendsList":
            assert reply["friends"]["own_code"]
    if args.draft:
        viewer = login(api, "delta")
        with viewer.open(api + "/profile?playing=true", timeout=15) as response:
            assert response.headers["X-Warzone-Raid-Draft"] == "2"
            features = response.headers["X-Warzone-Profile-Features"]
            assert features and {"delta=2", "command_id", "error=insufficient_energy"} <= {
                item.strip() for item in features.split(",")
            }
            current = json.load(response)

        def dialogue():
            while (current["state"]["mission"]["battle"].get("story") or {}).get("message"):
                action({"Mission": "AdvanceDialogue"})

        action({"Mission": {"Open": "mission_1"}})
        dialogue()
        unit = current["state"]["mission"]["battle"]["roster"][0]["type_id"]
        edits = [
            {"Place": [[7, 12], unit]},
            {"Reposition": ["player_1", [8, 12]]},
            {"Unplace": "player_1"},
            {"Place": [[7, 12], unit]},
        ]
        before = current["revision"]
        action({"StartRaid": edits}, expected=400)
        action({"StartMission": edits + [edits[-1]]}, expected=400)
        action({"StartMission": edits}, "campaign_start")
        assert current["revision"] == before + 1
        assert current["state"]["mission"]["battle"]["phase"] == "battle"
        dialogue()
        action({"Mission": "Skip"}, "campaign_turn")
        dialogue()
        action({"Mission": "Retreat"})
        assert current["state"].get("mission") is None
    for row in measurements:
        if row["operation"] in ("status", "settings", "rotate", "battle_turn", "campaign_turn"):
            assert row["bytes"] < row["snapshot_bytes"] / 10, row
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(
        json.dumps({"snapshot_equivalence": True, "measurements": measurements}, indent=2) + "\n"
    )
    print(json.dumps(measurements, indent=2))


if __name__ == "__main__":
    main()
