#!/usr/bin/env python3
"""Verify a prepared bot pool on an isolated local PostgreSQL/API only."""

import argparse
import concurrent.futures
import json
import time
from pathlib import Path
from urllib.request import Request

from pvp_delta_smoke import apply as apply_delta
from pvp_smoke import fixture_id, login, origin, psql, request


def literal(value):
    return "'" + value.replace("'", "''") + "'"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", type=origin, required=True)
    parser.add_argument("--db", required=True)
    parser.add_argument("--profiles", type=Path, required=True)
    parser.add_argument(
        "--browser-cookie", type=Path, help="prepare an extra level-40 battle for a browser check"
    )
    parser.add_argument("--out", type=Path, default=Path(".local/review/pvp-bots/api.json"))
    args = parser.parse_args()
    api = args.origin + "/api/pvp"
    manifest = json.loads((args.profiles / "manifest.json").read_text())
    summaries = {s["id"]: s for s in manifest["bots"]}
    assert manifest["generator_version"] == 16 and len(summaries) == 720
    for level in range(5, 41):
        for slot in range(20):
            bot = summaries[f"pvp-bot-{level:02}-{slot:02}"]
            assert bot["difficulty"] == (slot // 4 + 1 if slot < 16 else slot - 15)
            assert (bot["style"] == "player") == (slot >= 16)
            assert bot["resources"][0] == bot["caps"][0] > 0

    def sql(text):
        return psql(args.db, text).strip()

    viewers = {name: login(api, name) for name in ["alpha", "bravo"]}
    for viewer in viewers.values():
        request(viewer, api + "/profile?playing=true")
    ids = {
        name: sql(f"SELECT id FROM accounts WHERE identity='tg:{fixture_id(name)}'")
        for name in viewers
    }
    timings = []

    def install(name, level, slot=8, *, protected=False):
        state = json.loads((args.profiles / f"pvp-bot-{level:02}-{slot:02}.json").read_text())
        assert not state.get("mission")
        truce = int(time.time()) + 3600 if protected else 0
        if protected:
            state["systems"]["preferences"]["truceUntil"] = truce
        assert sql(f"SELECT count(*) FROM active_raids WHERE attacker={literal(ids[name])}") == "0"
        sql(
            f"UPDATE game_profiles SET state={literal(json.dumps(state, ensure_ascii=False, separators=(',', ':')))},revision=revision+1,base_level={level},base_honor=0,truce_until={truce},scene_seed={literal(state['seed_sha256'])},view_state=NULL,raid_history=NULL,raid_history_revision=NULL WHERE account_id={literal(ids[name])}"
        )
        return request(viewers[name], api + "/profile?playing=true")

    def post(name, current, operation):
        started = time.perf_counter()
        response = viewers[name].open(
            Request(
                api + "/profile/action",
                data=json.dumps(
                    {"revision": current["revision"], "operation": operation, "delta": 2}
                ).encode(),
                headers={"Content-Type": "application/json"},
            ),
            timeout=30,
        )
        raw = response.read()
        reply = json.loads(raw)
        assert reply["protocol"] == 2 and reply["from_revision"] == current["revision"]
        updated = {**reply, "state": apply_delta(current["state"], reply["delta"])}
        label = operation if isinstance(operation, str) else next(iter(operation))
        if isinstance(operation, dict) and "Mission" in operation:
            value = operation["Mission"]
            label += ":" + (value if isinstance(value, str) else next(iter(value)))
        timings.append(
            {
                "operation": label,
                "ms": round((time.perf_counter() - started) * 1000, 2),
                "bytes": len(raw),
                "server_timing": response.headers.get("Server-Timing", ""),
            }
        )
        return updated

    def enabled(target=None):
        sql(
            "UPDATE pvp_bots SET enabled="
            + ("slot < 20" if target is None else f"(account_id={literal(target)})")
        )

    def clean(name, profile):
        mission = profile["state"].get("mission")
        if mission:
            if mission["battle"]["phase"] == "placement":
                profile = post(name, profile, {"Mission": "CancelPlacement"})
            else:
                if mission["battle"]["result"] is None:
                    profile = post(name, profile, {"Mission": "Surrender"})
                profile = post(name, profile, {"Mission": "Return"})
        return profile

    # Humans in range take precedence among unseen opponents; bots fill the pool.
    current = install("alpha", 5)
    install("bravo", 5)
    # An online defender is eligible before protection starts.
    current = post("alpha", current, "FindOpponent")
    assert (
        sql(f"SELECT defender FROM active_raids WHERE attacker={literal(ids['alpha'])}")
        == ids["bravo"]
    )
    current = clean("alpha", current)
    request(viewers["bravo"], api + "/profile?playing=true")

    # Simultaneous searches may select the same bot or different unlocked bots.
    # Keep both humans out of the opponent pool while they preview bots.
    states = {name: install(name, 5, protected=True) for name in viewers}
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        searches = dict(
            zip(
                viewers,
                pool.map(lambda name: post(name, states[name], "FindOpponent"), viewers),
                strict=True,
            )
        )
    for name, profile in searches.items():
        defender = sql(f"SELECT defender FROM active_raids WHERE attacker={literal(ids[name])}")
        assert defender.startswith("pvp-bot-05-"), defender
        amounts = json.loads(
            sql(f"SELECT amounts FROM pvp_bot_escrows WHERE attacker={literal(ids[name])}")
        )
        offered = profile["raid"]["opponent"]["resources"]
        assert all(
            0 <= amount <= budget // 10 for amount, budget in zip(amounts, offered, strict=True)
        )
        restored = request(login(api, name), api + "/profile")
        assert restored["state"] == profile["state"]
    for name, profile in searches.items():
        clean(name, profile)
    assert sql("SELECT count(*) FROM pvp_bot_escrows") == "0"

    battles = []
    for level, slot in [(5, 0), (10, 3), (14, 4), (21, 9), (25, 12), (40, 15), (30, 18)]:
        target = f"pvp-bot-{level:02}-{slot:02}"
        enabled(target)
        profile = install("alpha", level)
        profile = post("alpha", profile, "FindOpponent")
        # Read the assigned nickname, including any collision suffix.
        defender = sql(f"SELECT defender FROM active_raids WHERE attacker={literal(ids['alpha'])}")
        assert defender == target, (defender, target)
        nickname = sql(f"SELECT nickname FROM account_nicknames WHERE account_id={literal(target)}")
        assert nickname and profile["raid"]["opponent"]["name"] == nickname
        raid = profile["raid"]
        owned = {tuple(p) for p in raid["opponent"]["owned_plots"]}
        assert len(owned) == summaries[target]["plots"]
        battle = profile["state"]["mission"]["battle"]
        roster = list(battle["roster"])
        enemies = [u for u in battle["units"] if u["enemy"] and u["kind"] == "unit"]
        water = {(x - 16, y - 16) for x, y, kind in raid["map_data"] if kind == 7000}
        cells = sorted(
            {
                (x, y)
                for z in raid["zones"]
                for x in range(z["x"], z["x"] + z["w"])
                for y in range(z["y"], z["y"] + z["h"])
            }
            - water,
            key=lambda p: min(
                max(abs(p[0] + 16 - u["x"]), abs(p[1] + 16 - u["y"])) for u in enemies
            ),
        )
        assert all((x // 6, y // 6) not in owned for x, y in cells)
        deployed = 0
        available_cells = iter(cells)
        for unit in sorted(roster, key=lambda u: (u["type_id"] not in [2017, 2011], u["type_id"])):
            for cell in available_cells:
                old = len(profile["state"]["mission"]["battle"]["units"])
                try:
                    updated = post(
                        "alpha", profile, {"Mission": {"Place": [list(cell), unit["type_id"]]}}
                    )
                except Exception as error:
                    if getattr(error, "code", None) == 400:
                        continue
                    raise
                if len(updated["state"]["mission"]["battle"]["units"]) > old:
                    profile = updated
                    deployed += 1
                    break
            else:
                raise AssertionError(
                    f"Insufficient landing space for {target}: deployed {deployed}/{len(roster)}"
                )
        profile = post("alpha", profile, {"Mission": "Start"})
        assert request(viewers["alpha"], api + "/profile")["state"] == profile["state"]
        turn_times = []
        for turn in range(5):
            battle = profile["state"]["mission"]["battle"]
            if battle["result"] is not None:
                break
            own = [u for u in battle["units"] if u["own"] and u["hp"] > 0]
            enemy = [
                u
                for u in battle["units"]
                if not u["own"]
                and (u["enemy"] or u["kind"] in ["building", "decor"])
                and u["hp"] > 0
            ]
            options = [
                (u, e)
                for u in own
                for e in enemy
                if max(abs(u["x"] - e["x"]), abs(u["y"] - e["y"])) <= u["distance"]
            ]
            options.sort(key=lambda pair: (pair[1]["kind"] != "building", pair[1]["hp"]))
            command = (
                {"Mission": {"Attack": [options[0][0]["uid"], options[0][1]["uid"]]}}
                if options
                else {"Mission": "Skip"}
            )
            profile = post("alpha", profile, command)
            turn_times.append(timings[-1]["ms"])
            if turn == 1:
                assert request(login(api, "alpha"), api + "/profile")["state"] == profile["state"]
        earned = [
            sum(item["stolen"][i] for item in profile["state"]["mission"]["battle"]["pvp"]["loot"])
            for i in range(3)
        ]
        profile = clean("alpha", profile)
        assert sql("SELECT count(*) FROM pvp_bot_escrows") == "0"
        assert (
            sql(
                "SELECT count(*) FROM league_week_scores w JOIN pvp_bots b ON b.account_id=w.account_id"
            )
            == "0"
        )
        battles.append(
            {
                "target": target,
                "army": len(roster),
                "deployed": deployed,
                "turn_ms": turn_times,
                "loot": earned,
            }
        )
        print(json.dumps(battles[-1]), flush=True)
    enabled()
    assert any(any(b["loot"]) for b in battles), (
        "Expected actual building loot in at least one battle"
    )
    if args.browser_cookie:
        target = "pvp-bot-40-04"
        enabled(target)
        profile = install("alpha", 40)
        profile = post("alpha", profile, "FindOpponent")
        raid = profile["raid"]
        battle = profile["state"]["mission"]["battle"]
        enemies = [u for u in battle["units"] if u["enemy"] and u["kind"] == "unit"]
        cells = sorted(
            {
                (x, y)
                for z in raid["zones"]
                for x in range(z["x"], z["x"] + z["w"])
                for y in range(z["y"], z["y"] + z["h"])
            },
            key=lambda p: min(
                max(abs(p[0] + 16 - u["x"]), abs(p[1] + 16 - u["y"])) for u in enemies
            ),
        )
        cells = iter(cells)
        for unit in battle["roster"][:5]:
            for cell in cells:
                try:
                    updated = post(
                        "alpha", profile, {"Mission": {"Place": [list(cell), unit["type_id"]]}}
                    )
                except Exception as error:
                    if getattr(error, "code", None) == 400:
                        continue
                    raise
                profile = updated
                break
            else:
                raise AssertionError("No browser landing cell")
        profile = post("alpha", profile, {"Mission": "Start"})
        enabled()
        jar = next(h.cookiejar for h in viewers["alpha"].handlers if hasattr(h, "cookiejar"))
        cookie = next(iter(jar))
        args.browser_cookie.write_text(json.dumps([cookie.name, cookie.value]))
        args.browser_cookie.chmod(0o600)
    report = {
        "bot_count": len(summaries),
        "human_precedence": True,
        "concurrent_search": True,
        "new_browser_resume": True,
        "no_bot_league_scores": True,
        "escrows_settled": True,
        "battles": battles,
        "requests": timings,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(
        "Verified bot matchmaking, full-army deployment, real battles, delta/snapshot equivalence and escrow cleanup",
        flush=True,
    )


if __name__ == "__main__":
    main()
