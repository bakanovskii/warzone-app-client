#!/usr/bin/env python3
"""Verify private raid history against HTTP replies on a seeded local test database."""

import argparse
import http.client
import json
from pathlib import Path
from urllib.request import Request

from pvp_delta_smoke import patch
from pvp_smoke import (
    ACCOUNTS,
    action,
    expire_fixture_presence,
    fixture_id,
    login,
    origin,
    psql,
    request,
    require_test_database,
)


def check_defence_trial(database):
    """Keep the original and replacement cohorts separate when their raids overlap."""
    report = Path(__file__).with_name("pvp_defence_trial.sql").read_text()
    fixtures = """
        CREATE TEMP VIEW raid_replays
          (battle_id, result_id, attacker, defender, defender_is_bot, defence_trial, defence_ai)
        AS VALUES (1, 1, 10, 11, true, 'thirds-v1', 'siege-mix-v4-131226'),
                  (2, 2, 20, 11, true, 'thirds-v2', 'siege-g2-131226'),
                  (3, NULL, 30, 11, true, 'thirds-v2', 'rule-based'),
                  (4, NULL, 30, 40, false, 'thirds-v2', 'siege-mini-v2-puct24'),
                  (5, NULL, 40, 11, true, NULL, 'rule-based'),
                  (6, 3, 50, 11, false, 'thirds-v3', 'siege-g15-171226');
        CREATE TEMP VIEW raid_results (id, won) AS VALUES (1, false), (2, true), (3, true);
        CREATE TEMP VIEW raid_details (result_id, stars) AS VALUES (1, 2), (2, 0), (3, 0);
        CREATE TEMP VIEW active_raids (battle_id) AS VALUES (3);
        CREATE TEMP VIEW raid_replay_all_steps (battle_id, defence_ai, defence_ai_micros)
        AS VALUES (1, 'siege-mix-v4-131226', 100),
                  (2, 'siege-g2-131226', 200), (2, 'rule-based', 50),
                  (6, 'siege-g15-171226', 220);
        CREATE TEMP VIEW trial_report AS
    """
    rows = json.loads(psql(database, fixtures + report + "SELECT json_agg(r) FROM trial_report r;"))
    arms = {(r["defence_trial"], r["target"], r["defence_ai"]): r for r in rows}
    assert len(arms) == 18 and sum(r["assigned"] for r in rows) == 5
    assert ("thirds-v3", "bot", "rule-based") not in arms
    g15 = arms["thirds-v3", "player", "siege-g15-171226"]
    assert (g15["assigned"], g15["defence_wins"], g15["replies"]) == (1, 1, 1)
    mix = arms["thirds-v1", "bot", "siege-mix-v4-131226"]
    g2 = arms["thirds-v2", "bot", "siege-g2-131226"]
    assert (mix["assigned_pct"], mix["defence_wins"], mix["stars_2"]) == (100, 0, 1)
    assert (g2["assigned_pct"], g2["defence_wins"], g2["stars_0"]) == (50, 1, 1)
    assert (g2["replies"], g2["fallback_replies"], g2["unexpected_replies"]) == (2, 1, 0)
    assert arms["thirds-v2", "bot", "rule-based"]["in_progress"] == 1
    assert arms["thirds-v2", "player", "siege-mini-v2-puct24"]["interrupted"] == 1


def check(api, database, name, retreat):
    browser = login(api, name)
    snapshot = request(browser, api + "/profile")
    # Pin a live garrison through the ordinary matchmaking presence filter.
    # Other fixture attackers may have lost their entire roster in earlier cases.
    expire_fixture_presence(database, ("alpha",))
    for other in ACCOUNTS:
        if other not in ("alpha", name):
            peer = login(api, other)
            request(peer, api + "/profile?playing=true")
    opened = action(browser, api, snapshot, "FindOpponent")
    mission = opened["raid"]
    battle = opened["state"]["mission"]["battle"]
    water = {(x - 16, y - 16) for x, y, kind in mission["map_data"] if kind == 7000}
    blocked = {(e["x"], e["y"]) for e in mission["obstacles"]}
    enemies = [u for u in battle["units"] if u["enemy"] and u["kind"] == "unit"]
    cells = {
        (x, y)
        for z in mission["zones"]
        for x in range(z["x"], z["x"] + z["w"])
        for y in range(z["y"], z["y"] + z["h"])
    } - (water | blocked)
    choose_cell = max if retreat else min
    cell = choose_cell(
        cells,
        key=lambda p: (
            min(max(abs(u["x"] - p[0] - 16), abs(u["y"] - p[1] - 16)) for u in enemies),
            p,
        ),
    )
    unit = battle["roster"][0]["type_id"]
    placed = action(browser, api, opened, {"Mission": {"Place": [cell, unit]}})
    deployment = placed["state"]["mission"]["battle"]
    actor = next(u["uid"] for u in deployment["units"] if u["own"])
    state = action(browser, api, placed, {"Mission": "Start"})

    def sql(statement, **params):
        return psql(database, statement, **params).strip()

    battle_id = int(
        sql(
            "SELECT battle_id FROM active_raids JOIN accounts ON id=attacker WHERE identity=:'who'",
            who=f"tg:{fixture_id(name)}",
        )
    )
    archived = json.loads(
        sql(
            "SELECT json_build_array(mission,deployment,format_version,rules_version)"
            " FROM raid_replays WHERE battle_id=:'id'",
            id=battle_id,
        )
    )
    assert archived[:3] == [mission, deployment, 1] and len(archived[3]) == 64
    turns = [("Start", state)]
    start_honor = state["state"]["systems"]["preferences"].get("honor", 0)
    defender_before = int(
        sql(
            "SELECT p.base_honor FROM game_profiles p JOIN raid_replays b ON b.defender=p.account_id"
            " WHERE battle_id=:'id'",
            id=battle_id,
        )
    )
    action(browser, api, state, {"Mission": {"Move": ["unknown-unit", cell]}}, expected=400)
    if retreat:
        # Lose the HTTP response after the server commits; the client has only its old revision.
        req = Request(api + "/profile/action")
        for handler in browser.handlers:
            if hasattr(handler, "cookiejar"):
                handler.cookiejar.add_cookie_header(req)
        connection = http.client.HTTPConnection(req.host, timeout=15)
        body = {"revision": state["revision"], "operation": {"Mission": "Skip"}}
        connection.request(
            "POST",
            req.selector,
            json.dumps(body),
            {
                **dict(browser.addheaders),
                "Content-Type": "application/json",
                "Cookie": req.get_header("Cookie"),
            },
        )
        response = connection.getresponse()
        assert response.status == 200
        response.close()
        connection.close()
        action(browser, api, state, {"Mission": "Skip"}, expected=409)
        state = request(browser, api + "/profile")
        turns.append(("Skip", state))
        assert not state["state"]["mission"]["battle"]["result"]
        state = action(browser, api, state, {"Mission": "Retreat"})
        turns.append(("Retreat", state))
        assert state["state"].get("mission") is None
    else:
        for _ in range(50):
            battle = state["state"]["mission"]["battle"]
            if battle["result"]:
                break
            if battle["pvp"].get("messages"):
                command = "PvpDialogue"
            else:
                # Probe actual legal player shots, otherwise let the garrison advance.
                for target in sorted(enemies, key=lambda u: u["uid"]):
                    command = {"Attack": [actor, target["uid"]]}
                    body = {"revision": state["revision"], "operation": {"Mission": command}}
                    try:
                        reply = request(browser, api + "/profile/action", body)
                    except RuntimeError as err:
                        if getattr(err.__cause__, "code", None) == 400:
                            continue
                        raise
                    break
                else:
                    command = "Skip"
                if isinstance(command, dict):
                    state = reply
                    turns.append((command, state))
                    continue
            state = action(browser, api, state, {"Mission": command})
            turns.append((command, state))
        assert state["state"]["mission"]["battle"]["result"]
        action(browser, api, state, {"Mission": "Return"})

    reconstructed = deployment
    events_seen = set()
    rows = json.loads(
        sql(
            "SELECT json_agg(row_to_json(s) ORDER BY revision) FROM raid_replay_all_steps s"
            " WHERE battle_id=:'id'",
            id=battle_id,
        )
    )
    for row, (command, reply) in zip(rows, turns, strict=True):
        assert (row["revision"], row["command"]) == (reply["revision"], command)
        assert row["rules_version"] == archived[3]
        if row["battle_delta"]:
            reconstructed = patch(reconstructed, row["battle_delta"])
        if reply["state"].get("mission"):
            assert reconstructed == reply["state"]["mission"]["battle"]
        if not (retreat and command == "Skip"):
            assert row["events"] == reply["visuals"]
        events_seen.update(e.get("Attack", e.get("Move", {})).get("uid") for e in row["events"])
    summary = json.loads(
        sql("SELECT row_to_json(h) FROM raid_battle_history h WHERE battle_id=:'id'", id=battle_id)
    )
    defender_after = int(
        sql("SELECT base_honor FROM game_profiles WHERE account_id=:'who'", who=summary["defender"])
    )
    assert summary["replay_status"] == "complete" and summary["result_id"] > 0
    assert summary["attacker_won"] == (reconstructed["result"] == "win")
    assert summary["stars"] == int(
        sql("SELECT stars FROM raid_details WHERE result_id=:'id'", id=summary["result_id"])
    )
    assert summary["defender_honor_delta"] == defender_after - defender_before
    assert (
        summary["attacker_honor_delta"]
        == state["state"]["systems"]["preferences"].get("honor", 0) - start_honor
    )
    if not retreat:
        assert actor in events_seen and any(u["uid"] in events_seen for u in enemies)
    print(f"{name}: battle {battle_id}, {len(rows)} confirmed steps, {reconstructed['result']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", type=origin, required=True)
    parser.add_argument("--db", required=True)
    args = parser.parse_args()
    require_test_database(args.db)
    check_defence_trial(args.db)
    api = args.origin + "/api/pvp"
    # Create the defender before the first search on an empty test database.
    request(login(api, "alpha"), api + "/profile")
    check(api, args.db, "echo", False)
    check(api, args.db, "delta", True)


if __name__ == "__main__":
    main()
