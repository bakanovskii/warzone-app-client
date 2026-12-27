#!/usr/bin/env python3
"""Exercise a server-owned Warzone profile and the normal PvP battle via the test Telegram webhook."""

import argparse
import json
import os
import re
import socket
import subprocess
import sys
import time
from http.cookiejar import CookieJar
from pathlib import Path
from secrets import randbelow
from urllib.error import HTTPError
from urllib.parse import parse_qs, urljoin, urlsplit
from urllib.request import HTTPCookieProcessor, Request, build_opener, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from identity.telegram_links import telegram_links

WEBHOOK_SECRET = "warzone_local_telegram_fixture_only"
TEST_SKALOV = 2100
TEST_ZOMBIE_PAIR = 2112  # One queue entry grants both the regular and Fast Zombie.

ACCOUNTS = (
    "alpha",
    "bravo",
    "charlie",
    "delta",
    "echo",
    "foxtrot",
    "golf",
)
AI_BASES = {
    "ai-rifles": "Тест Пехота",
    "ai-snipers": "Тест Снайперы",
    "ai-rush": "Тест Рывок",
    "ai-armor": "Тест Броня",
    "ai-hq": "Тест Охрана штаба",
    "ai-gambit": "Тест Гамбит",
    "ai-tester": "Тест Атака",
}
LOGIN_ACCOUNTS = (*ACCOUNTS, *AI_BASES)

TEST_BUILDINGS = {
    "echo": {1007, 1010, 1016},
    "foxtrot": {1019, 1021},
    "golf": {1016, 1020, 1038},
}


def origin(value):
    url = urlsplit(value)
    if url.scheme != "http" or url.hostname != "127.0.0.1" or url.path not in ("", "/"):
        raise argparse.ArgumentTypeError("Use a local HTTP test endpoint on 127.0.0.1")
    return value.rstrip("/")


def request(opener, url, body=None, method=None, expected=200, extra_headers=None):
    request = Request(
        url,
        data=json.dumps(body).encode() if body is not None else None,
        headers={"Content-Type": "application/json", **(extra_headers or {})},
        method=method,
    )
    try:
        response = opener.open(request, timeout=12)
    except HTTPError as error:
        if error.code == expected:
            return None
        raise RuntimeError(
            f"{method or request.get_method()} {url}: {error.read().decode()}"
        ) from error
    with response:
        if response.status != expected:
            raise RuntimeError(f"Expected {expected}, got {response.status} for {url}")
        return json.load(response) if response.status != 204 else None


def fixture_id(name):
    if name not in LOGIN_ACCOUNTS:
        raise SystemExit(f"Укажи один из тестовых аккаунтов: {', '.join(LOGIN_ACCOUNTS)}.")
    return 900_000_001 + LOGIN_ACCOUNTS.index(name)


def telegram_code(api, link, name):
    # Reserve high synthetic IDs outside the named fixtures and real Telegram accounts.
    user = (1 << 51) + randbelow(1 << 50) if name == "new" else fixture_id(name)
    url = urlsplit(link)
    start = parse_qs(url.query).get("start", [""])[0]
    if (
        url.scheme != "https"
        or url.netloc != "t.me"
        or url.path != "/" + telegram_links().bot_username
        or not re.fullmatch(r"[0-9a-f]{32}", start)
    ):
        raise SystemExit("Укажи ссылку из кнопки «Открыть Telegram».")
    reply = request(
        build_opener(),
        api + "/telegram/webhook",
        {
            "message": {
                "from": {"id": user, "is_bot": False},
                "chat": {"id": user, "type": "private"},
                "text": "/start " + start,
            }
        },
        extra_headers={"X-Telegram-Bot-Api-Secret-Token": WEBHOOK_SECRET},
    )
    match = re.search(r"\b[0-9]{6}\b", reply.get("text", ""))
    if match is None:
        raise SystemExit(reply.get("text") or "Тестовый бот не получил ссылку.")
    return match[0]


def game_browser(api):
    """Pin one build per test session, including raw OpenerDirector.open calls."""
    browser = build_opener(HTTPCookieProcessor(CookieJar()))
    try:
        with urlopen(urljoin(api, "/version.json"), timeout=12) as response:
            manifest = json.load(response)
    except HTTPError as error:
        if error.code != 404:
            raise
        # A standalone test API has no static file routes. It can also run
        # before the first local web build, without a version check.
        default = Path(__file__).resolve().parents[2] / "web/dist/version.json"
        path = Path(os.environ.get("WARZONE_WEB_VERSION", default))
        if "WARZONE_WEB_VERSION" not in os.environ and not path.exists():
            return browser
        manifest = json.loads(path.read_text())
    build = manifest.get("build") if isinstance(manifest, dict) else None
    if not isinstance(build, str) or not re.fullmatch(r"[a-f0-9]{20}", build):
        raise RuntimeError("Invalid web build identifier in version.json")
    browser.addheaders.append(("X-Warzone-Build", build))
    return browser


def login(api, name):
    browser = game_browser(api)
    challenge = request(browser, api + "/telegram/start", {})
    verify = api + "/telegram/verify"
    body = {"challenge": challenge["challenge"], "code": "x"}
    request(browser, verify, body, expected=400)
    code = telegram_code(api, challenge["url"], name)
    telegram_code(api, challenge["url"], name)
    request(
        browser, verify, {**body, "code": "000001" if code == "000000" else "000000"}, expected=400
    )
    request(browser, verify, {**body, "code": code})
    request(browser, verify, {**body, "code": code}, expected=400)
    return browser


def action(browser, api, profile, operation, expected=200, **extra):
    return request(
        browser,
        api + "/profile/action",
        {"revision": profile["revision"], "operation": operation, **extra},
        expected=expected,
    )


def expire_fixture_presence(database, names=ACCOUNTS):
    """Advance only test accounts to offline; active-raid protection stays intact."""
    identities = ",".join(f"'tg:{fixture_id(name)}'" for name in names)
    psql(
        database,
        f"""DELETE FROM player_presence WHERE account_id IN (
        SELECT id FROM accounts WHERE identity IN ({identities}))""",
    )


def check_battle(api, alpha, bravo):
    before = request(alpha, api + "/profile")
    target = request(bravo, api + "/profile")
    assert before["state"]["resources"]["level"] >= 5
    assert target["state"]["resources"]["level"] >= 5
    board = action(alpha, api, before, "LeagueStandings")["standings"]
    other = next(row for row in board if not row["own"])
    visit = action(alpha, api, before, {"VisitBase": other["base_code"]})
    assert not visit["changed"] and visit["revision"] == before["revision"]
    assert visit["state"] == before["state"] and "raid" not in visit
    assert visit["visit"]["name"] == other["name"]
    assert set(visit["visit"]) == {"name", "level", "plots", "objects"}
    assert visit["visit"]["level"] == target["state"]["resources"]["level"]
    assert any(e["type_id"] == 1000 for e in visit["visit"]["objects"])
    assert any(e["type_id"] >= 8000 for e in visit["visit"]["objects"])
    own = next(row for row in board if row["own"])
    action(alpha, api, before, {"VisitBase": own["base_code"]}, expected=400)
    owned = {tuple(plot) for plot in visit["visit"]["plots"]}
    cleared = next(
        uid
        for uid, e in target["state"]["entities"].items()
        if 8000 <= e["type"] < 8100
        and not e.get("isDeleted")
        and ((e["x"] - 16) // 6, (e["y"] - 16) // 6) in owned
    )
    target = action(bravo, api, target, {"ClearObstacle": cleared})
    assert target["state"]["entities"][cleared]["isDeleted"]
    action(
        alpha, api, before, {"Bank": 5}, expected=422, state={"resources": {"realMoney": 999999}}
    )
    action(alpha, api, before, {"Mission": {"Open": "online_raid"}}, expected=400)
    action(alpha, api, before, {"Bank": 5}, expected=400)
    funded = action(alpha, api, before, {"ToggleAudio": "playSound"})
    action(alpha, api, before, {"Bank": 5}, expected=409)
    # Bravo has an active session. Being online does not prevent an attack.
    battle = action(alpha, api, funded, "FindOpponent")
    action(alpha, api, battle, {"Mission": "NextOpponent"}, expected=400)
    mission = battle["raid"]
    assert mission["mission"] == "online_raid"
    assert all(e["uid"] != cleared for e in mission["obstacles"])
    assert battle["state"]["mission"]["battle"]["pvp"] is not None
    price = 10 * (funded["state"]["resources"]["level"] // 3)
    assert (
        battle["state"]["resources"]["playMoney"]
        == funded["state"]["resources"]["playMoney"] - price
    )
    water = {(x - 16, y - 16) for x, y, kind in mission["map_data"] if kind == 7000}
    obstacles = {(e["x"], e["y"]) for e in mission["obstacles"]}
    assert obstacles
    assert not any(u["kind"] == "obstacle" for u in battle["state"]["mission"]["battle"]["units"])
    assert all(z["w"] == z["h"] == 3 for z in mission["zones"])
    landing = [
        (i, j)
        for z in mission["zones"]
        for i in range(z["x"], z["x"] + z["w"])
        for j in range(z["y"], z["y"] + z["h"])
        if (i, j) not in water
    ]
    blocked = next(p for p in landing if p in obstacles)
    position, destination, *_ = (list(p) for p in landing if p not in obstacles)
    unit = battle["state"]["mission"]["battle"]["roster"][0]["type_id"]
    action(alpha, api, battle, {"Mission": {"Place": [[-16, -16], unit]}}, expected=400)
    action(alpha, api, battle, {"Mission": {"Place": [blocked, unit]}}, expected=400)
    battle = action(alpha, api, battle, {"Mission": {"Place": [position, unit]}})
    placed = next(u["uid"] for u in battle["state"]["mission"]["battle"]["units"] if u["own"])
    action(alpha, api, battle, {"Mission": {"Reposition": [placed, blocked]}}, expected=400)
    battle = action(alpha, api, battle, {"Mission": {"Reposition": [placed, destination]}})
    moved = next(u for u in battle["state"]["mission"]["battle"]["units"] if u["uid"] == placed)
    assert [moved["x"] - 16, moved["y"] - 16] == destination
    assert battle["visuals"] == []
    battle = action(alpha, api, battle, {"Mission": "Start"})
    action(alpha, api, battle, {"Mission": "NextOpponent"}, expected=400)
    enemy = next(u["uid"] for u in battle["state"]["mission"]["battle"]["units"] if u["enemy"])
    action(alpha, api, battle, {"Mission": {"Move": [enemy, position]}}, expected=400)
    restored = request(alpha, api + "/profile")
    assert restored["raid"]["entities"] == mission["entities"]
    assert restored["raid"]["obstacles"] == mission["obstacles"]
    assert restored["state"] == battle["state"]
    paused = action(alpha, api, battle, {"Mission": "Suspend"})
    battle = action(alpha, api, paused, {"Mission": {"Resume": "online_raid"}})
    ended = action(alpha, api, battle, {"Mission": "Surrender"})
    assert ended["state"]["mission"]["battle"]["result"] == "lose"
    returned = action(alpha, api, ended, {"Mission": "Return"})
    action(alpha, api, returned, {"Bank": 1}, expected=400)
    action(alpha, api, returned, "FindOpponent", expected=400)
    # Even a surrender with no building damage invalidates the old profile.
    action(bravo, api, target, "PvpStatus", expected=409)
    refreshed = request(bravo, api + "/profile")
    assert refreshed["revision"] == target["revision"] + 1
    status = action(bravo, api, refreshed, "PvpStatus")
    assert status["state"]["systems"]["preferences"]["pvpUnreadDefences"] == 1
    history = action(bravo, api, status, "DefenceHistory")
    assert history["state"]["systems"]["preferences"]["pvpUnreadDefences"] == 0
    result = history["defences"][0]
    assert result["won"] and "honor" in result and "resources" in result and "actions" not in result
    p = request(bravo, api + "/profile")["state"]["systems"]["preferences"]
    loss, one, two, three = mission["opponent"]["honor"]
    assert 0 < one < two < three <= 250 and loss == -three
    assert result["honor"] == p["honor"] == p["pvpWeeklyHonor"] == -loss
    assert p["honorLvL"] == p["bronzeLimit"]
    assert result["stars"] == 0 and result["level"] == 5
    assert result["resources"] == [0, 0, 0]
    assert not result["can_recover"] and not result["can_revenge"]
    action(bravo, api, history, {"Revenge": result["id"]}, expected=400)
    assert result["can_replay"]
    replay = action(bravo, api, history, {"Replay": result["id"]})
    assert not replay["changed"] and replay["revision"] == history["revision"]
    movie = replay["replay"]
    assert movie["defender_won"] and movie["mission"]["mission"] == "online_raid"
    assert any(unit["uid"] == placed for unit in movie["units"])
    assert all(unit.get("profile") is None for unit in movie["units"])
    action(alpha, api, returned, {"Replay": result["id"]}, expected=400)
    standings = action(bravo, api, history, "LeagueStandings")["standings"]
    player = next(row for row in standings if row["own"])
    assert player["honor"] == result["honor"] and player["rank"] == 1
    assert all("identity" not in row for row in standings)
    print("Verified online defence, deployment, replay and no revenge without losses", flush=True)


def check_rotation(api, alpha):
    state = request(alpha, api + "/profile")
    first = action(alpha, api, state, "FindOpponent")
    state = action(alpha, api, first, {"Mission": "CancelPlacement"})
    second = action(alpha, api, state, "FindOpponent")
    assert first["raid"]["opponent"]["name"] != second["raid"]["opponent"]["name"]
    changed = action(alpha, api, second, {"Mission": "NextOpponent"})
    before = second["state"]["resources"]
    assert changed["state"]["resources"]["playMoney"] == before["playMoney"] - 10 * (
        before["level"] // 3
    )
    seen = {m["raid"]["opponent"]["name"] for m in (first, second, changed)}
    assert len(seen) == 3
    for _ in range(2):
        changed = action(alpha, api, changed, {"Mission": "NextOpponent"})
        name = changed["raid"]["opponent"]["name"]
        assert name not in seen
        seen.add(name)
    action(alpha, api, changed, {"Mission": "CancelPlacement"})
    print("Verified rotation after cancel, next opponent and exact search cost", flush=True)


def psql(database, statement, **variables):
    bindings = [arg for key, value in variables.items() for arg in ("-v", f"{key}={value}")]
    return subprocess.run(
        ["psql", "-X", "-w", "-Atq", "-v", "ON_ERROR_STOP=1", "-d", database, *bindings],
        input=statement,
        capture_output=True,
        text=True,
        check=True,
    ).stdout


def test_database_url(database):
    options = {"dbname": database}
    for name in ("host", "port", "user", "password"):
        value = os.environ.get("PG" + name.upper())
        if value:
            options[name] = value

    def quote(value):
        return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"

    return " ".join(f"{key}={quote(value)}" for key, value in options.items())


def wait_for_rollover(database, expired_end):
    # The background worker advances the season. Standings only read its deadline.
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if int(psql(database, "SELECT ends FROM league_season WHERE singleton=1")) > expired_end:
            return
        time.sleep(0.2)
    raise RuntimeError(f"Test season ending at {expired_end} did not roll over")


def check_awards():
    root = Path(__file__).resolve().parents[2]
    binary = root / "target/server/debug/warzone-pvp"
    if not binary.is_file():
        raise SystemExit(
            "Build the PvP server first: CARGO_TARGET_DIR=target/server cargo build --manifest-path server/Cargo.toml --locked"
        )
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        listener.close()
        database = "warzone_awards_" + str(os.getpid())
        psql(os.environ.get("PGDATABASE", "postgres"), f"CREATE DATABASE {database}")
        env = os.environ | {
            "WARZONE_DATABASE_URL": test_database_url(database),
            "WARZONE_LISTEN": f"127.0.0.1:{port}",
            "WARZONE_TEST": "1",
            "WARZONE_TEST_RAIDS": "1",
        }
        env.pop("WARZONE_AUTH_KEY", None)
        with subprocess.Popen([binary], cwd=root, env=env) as server:
            try:
                # Loading the full debug pack can take over 30 s under load.
                for _ in range(1200):
                    if server.poll() is not None:
                        raise RuntimeError("PvP test server exited")
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                            break
                    except OSError:
                        time.sleep(0.1)
                else:
                    raise RuntimeError("PvP test server did not start")
                api = f"http://127.0.0.1:{port}/api/pvp"
                name = "foxtrot"
                player = login(api, name)
                before = request(player, api + "/profile")
                old_end = int(time.time()) - 180
                old_schedule = json.dumps(
                    [
                        [{"banknotes": 0}, {"banknotes": 0}],
                        [{"banknotes": 25}, {"banknotes": 0}],
                        [{"banknotes": 50, "zombie": True}, {"banknotes": 25}],
                        [
                            {"banknotes": 100, "zombie": True, "scout": True},
                            {"banknotes": 50, "zombie": True},
                        ],
                    ]
                )
                account = psql(
                    database, f"SELECT id FROM accounts WHERE identity='tg:{fixture_id(name)}'"
                ).strip()
                assert re.fullmatch(r"[0-9a-f]{32}", account)
                psql(
                    database,
                    f"""
                    BEGIN;
                    UPDATE league_season SET ends={old_end} WHERE singleton=1;
                    UPDATE league_week_rules SET season_end={old_end},version=1,schedule=:'schedule';
                    INSERT INTO league_week_scores VALUES({old_end},'{account}',2100);
                    UPDATE game_profiles
                      SET state=jsonb_set(state::jsonb,'{{systems,preferences,honor}}','4500')::text,
                          base_honor=4500, view_state=NULL
                      WHERE account_id='{account}';
                    COMMIT;
                """,
                    schedule=old_schedule,
                )
                wait_for_rollover(database, old_end)
                result = action(player, api, before, "LeagueStandings")
                state = result["state"]
                prefs = state["systems"]["preferences"]
                assert (prefs["pvpWeeklyHonor"], prefs["honor"], prefs["league"]) == (
                    0,
                    4500,
                    "wooden",
                )
                assert (
                    prefs["pvpRewardVersion"],
                    prefs["bronzeLimit"],
                    prefs["silverLimit"],
                    prefs["goldLimit"],
                ) == (8, 2000, 6000, 10000)
                assert (
                    state["resources"]["realMoney"]
                    == before["state"]["resources"]["realMoney"] + 100
                )
                for item in ("2112", "2113"):
                    assert state["inventory"][item] == before["state"]["inventory"].get(item, 0) + 1
                assert next(row for row in result["standings"] if row["own"])["honor"] == 0
                resumed = request(player, api + "/profile")
                assert resumed["revision"] == result["revision"]
                assert resumed["state"]["resources"] == state["resources"]
                assert resumed["state"]["entities"] == state["entities"]
                notice = result["award"]
                assert resumed["award"] == notice
                assert (notice["league"], notice["rank"], notice["reward"]) == (
                    3,
                    1,
                    {"banknotes": 100, "zombie": True, "scout": True},
                )
                seen = action(player, api, resumed, {"AcknowledgeAward": notice["id"]})
                assert "award" not in seen
                assert "award" not in request(player, api + "/profile")

                # Same signed-in session handles the queued grant, with no new OTP.
                for which in (("silver", 51, None), ("gold", 1, 1000)):
                    queue_test_grant(database, name, *which)
                funded = action(player, api, resumed, "PvpStatus")
                assert (
                    funded["state"]["resources"]["realMoney"]
                    == state["resources"]["realMoney"] + 1025
                )
                notice = funded["award"]
                assert notice["reward"]["small_cans"] == 1
                assert funded["state"]["inventory"]["4008"] == state["inventory"].get("4008", 0) + 1
                assert (notice["league"], notice["rank"], notice["reward"]["banknotes"]) == (
                    2,
                    51,
                    25,
                )
                second = action(player, api, funded, {"AcknowledgeAward": notice["id"]})["award"]
                assert (second["league"], second["rank"], second["reward"]["banknotes"]) == (
                    0,
                    0,
                    1000,
                )
                assert "award" not in action(
                    player, api, funded, {"AcknowledgeAward": second["id"]}
                )
                repeated = request(player, api + "/profile")
                assert "award" not in repeated and repeated["revision"] == funded["revision"]
                assert repeated["state"]["resources"] == funded["state"]["resources"]
                league, rank, points, prize = (
                    psql(
                        database,
                        f"""
                    SELECT league,rank,points,reward FROM league_award_history
                    WHERE account_id='{account}' AND season_end={old_end}
                    """,
                    )
                    .strip()
                    .split("|")
                )
                assert tuple(map(int, (league, rank, points))) == (3, 1, 2100)
                assert json.loads(prize) == {"banknotes": 100, "zombie": True, "scout": True}
                second_end = old_end + 60
                psql(
                    database,
                    f"""
                    BEGIN;
                    UPDATE league_week_rules SET season_end={second_end}
                    WHERE season_end=(SELECT ends FROM league_season);
                    UPDATE league_season SET ends={second_end};
                    INSERT INTO league_week_scores VALUES({second_end},'{account}',10000);
                    COMMIT;
                """,
                )
                wait_for_rollover(database, second_end)
                awarded = action(player, api, repeated, "LeagueStandings")
                assert awarded["state"]["systems"]["preferences"]["pvpRewardVersion"] == 9
                assert (awarded["award"]["league"], awarded["award"]["rank"]) == (3, 1)
                assert awarded["award"]["reward"] == {
                    "banknotes": 100,
                    "zombie": True,
                    "scout": False,
                    "skalov": True,
                    "full_cans": 3,
                }
                new_state = awarded["state"]
                assert (
                    new_state["resources"]["realMoney"]
                    == funded["state"]["resources"]["realMoney"] + 100
                )
                for item, delta in (("2112", 1), ("2113", 0), ("2100", 1), ("4000", 3)):
                    assert (
                        new_state["inventory"][item]
                        == funded["state"]["inventory"].get(item, 0) + delta
                    )
                current = request(player, api + "/profile")
                assert current["revision"] == awarded["revision"]
                assert current["state"]["entities"] == new_state["entities"]
                queue_test_grant(database, name, "gold", 0, None, TEST_ZOMBIE_PAIR)
                paired = request(player, api + "/profile")
                units = [
                    e["type"] for e in paired["state"]["entities"].values() if not e["isDeleted"]
                ]
                for unit in (2112, 2113):
                    assert units.count(unit) == 1
                assert paired["state"]["resources"] == new_state["resources"]
                assert paired.get("award") == current.get("award")
                assert request(player, api + "/profile")["revision"] == paired["revision"]
                seen = action(player, api, paired, {"AcknowledgeAward": paired["award"]["id"]})
                assert "award" not in seen
                # End the Scout week with the signed-in player exactly at #50
                # and a second gold player just below the main prize cutoff.
                third_end = second_end + 60
                psql(
                    database,
                    f"""
                    BEGIN;
                    UPDATE league_week_rules SET season_end={third_end}
                    WHERE season_end=(SELECT ends FROM league_season);
                    UPDATE league_season SET ends={third_end};
                    INSERT INTO accounts(id,identity,base_code)
                    SELECT 'rank-'||n,'rank-'||n,'rank-'||n FROM generate_series(1,50) n;
                    INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
                    SELECT 'rank-'||n,0,'{{}}',5,0,scene_seed FROM game_profiles
                    CROSS JOIN generate_series(1,50) n WHERE account_id='{account}';
                    INSERT INTO league_week_scores VALUES({third_end},'{account}',10001);
                    INSERT INTO league_week_scores
                    SELECT {third_end},'rank-'||n,10000+2*(50-n) FROM generate_series(1,50) n;
                    COMMIT;
                    """,
                )
                wait_for_rollover(database, third_end)
                scout = action(player, api, seen, "LeagueStandings")
                assert scout["state"]["systems"]["preferences"]["pvpRewardVersion"] == 8
                assert (scout["award"]["league"], scout["award"]["rank"]) == (3, 50)
                assert scout["award"]["reward"] == {
                    "banknotes": 100,
                    "zombie": True,
                    "scout": True,
                    "full_cans": 3,
                }
                assert scout["state"]["inventory"]["4000"] == new_state["inventory"]["4000"] + 3
                assert (
                    scout["state"]["resources"]["realMoney"]
                    == paired["state"]["resources"]["realMoney"] + 100
                )
                lower = psql(
                    database,
                    f"""SELECT reward FROM league_award_history
                    WHERE season_end={third_end} AND league=3 AND rank=51 AND points=10000""",
                )
                assert json.loads(lower) == {
                    "banknotes": 50,
                    "zombie": True,
                    "scout": False,
                    "full_cans": 3,
                }
                print(
                    "Verified legacy awards, v6 Skalov, v7 Scout, energy cans, and gold ranks 50 and 51."
                )
            finally:
                server.terminate()
                server.wait(timeout=10)
                psql(os.environ.get("PGDATABASE", "postgres"), f"DROP DATABASE {database}")


def require_test_database(database):
    if not psql(database, "SELECT to_regclass('local_test_grants')").strip():
        raise SystemExit("Сначала запусти PvP API с WARZONE_TEST=1 и этой базой.")


def test_account_id(database, name):
    if name in LOGIN_ACCOUNTS:
        return fixture_id(name)
    if name.isascii() and name.isdigit():
        telegram_id = int(name)
    else:
        identities = psql(
            database,
            """
            SELECT a.identity FROM accounts a
            LEFT JOIN account_nicknames n ON n.account_id = a.id
            WHERE a.identity LIKE 'tg:%' AND (a.base_code = :'name' OR n.nickname = :'name')
            LIMIT 2;
            """,
            name=name,
        ).splitlines()
        if len(identities) != 1:
            raise SystemExit(f"Не найден единственный тестовый аккаунт «{name}». Укажи код базы.")
        telegram_id = int(identities[0].removeprefix("tg:"))
    if not 0 < telegram_id < 2**52:
        raise SystemExit("Telegram ID вне поддерживаемого диапазона.")
    return telegram_id


def test_friend_bot(api, database, command, actor, peer):
    require_test_database(database)
    telegram_id = test_account_id(database, actor)
    user = {"id": telegram_id, "is_bot": False}
    if command in ("accept", "decline"):
        peer_id = test_account_id(database, peer)
        request_id = psql(
            database,
            """
            SELECT f.id FROM friendships f
            JOIN accounts sender ON sender.id = f.requester
            JOIN accounts receiver ON receiver.id = f.recipient
            WHERE f.status = 0
                AND sender.identity = :'sender' AND receiver.identity = :'receiver';
            """,
            sender=f"tg:{peer_id}",
            receiver=f"tg:{telegram_id}",
        ).strip()
        if not request_id:
            raise SystemExit(f"Нет входящего запроса от «{peer}» для «{actor}».")
        update = {
            "callback_query": {
                "id": "local-test",
                "from": user,
                "data": f"friend:{command}:{request_id}",
            },
        }
    else:
        message = {"list": "/friends", "requests": "/requests"}.get(command, f"/{command} {peer}")
        update = {
            "message": {
                "from": user,
                "chat": {"id": telegram_id, "type": "private"},
                "text": message,
            },
        }
    reply = request(
        build_opener(),
        api + "/telegram/webhook",
        update,
        extra_headers={"X-Telegram-Bot-Api-Secret-Token": WEBHOOK_SECRET},
    )
    print(reply["text"])


def queue_test_grant(database, name, league, rank, banknotes, unit_id=0, land_plots=0):
    require_test_database(database)
    telegram_id = test_account_id(database, name)
    identity = f"tg:{telegram_id}"
    if land_plots:
        if not 1 <= land_plots <= 512:
            raise SystemExit("Укажи число участков от 1 до 512.")
        league_id, rank, banknotes = 0, 0, 0
    elif unit_id:
        if unit_id not in (TEST_SKALOV, TEST_ZOMBIE_PAIR):
            raise SystemExit("Unknown test unit")
        league_id, rank, banknotes = 0, 0, 0
    elif banknotes is None:
        if rank < 1 or (league == "bronze" and rank > 50):
            raise SystemExit("За это место в выбранной лиге награды нет.")
        league_id = {"bronze": 1, "silver": 2, "gold": 3}[league]
    else:
        if not 0 < banknotes < 2**31 - 1:
            raise SystemExit("Укажи положительное количество банкнот меньше 2147483647.")
        league_id, rank = 0, 0
    if not psql(
        database,
        f"""
        INSERT INTO local_test_grants(account_id,league,rank,banknotes,unit_id,land_plots)
        SELECT id,{league_id},{rank},{banknotes or 0},{unit_id},{land_plots} FROM accounts WHERE identity='{identity}'
        RETURNING id
        """,
    ).strip():
        raise SystemExit("Тестовый аккаунт ещё не создан. Войди под ним один раз.")
    print(f"{name}: награда в очереди. Она появится на базе при обновлении профиля.")


def bot_attack(database, name):
    """Run one complete raid through the test server binary without starting a worker."""
    if database != "warzone_test" or not os.environ.get("PGHOST", "").startswith("/"):
        raise SystemExit("Для тестовой атаки укажи PGHOST с каталогом сокета и --db warzone_test.")
    require_test_database(database)
    identity = f"tg:{test_account_id(database, name)}"
    account = psql(
        database,
        "SELECT id FROM accounts WHERE identity = :'identity'",
        identity=identity,
    ).strip()
    if not account:
        raise SystemExit(f"Сначала войди на тестовый стенд как «{name}».")
    root = Path(__file__).resolve().parents[2]
    binary = Path(
        os.environ.get("WARZONE_PVP_BINARY", root / "target/server/debug/warzone-pvp")
    ).resolve()
    if not binary.is_file():
        raise SystemExit("Сначала собери warzone-pvp или укажи WARZONE_PVP_BINARY.")
    env = os.environ | {
        "WARZONE_DATABASE_URL": test_database_url(database),
        "WARZONE_TEST": "1",
        "WARZONE_PVP_AUTO_RAIDS": "0",
        "RUST_MIN_STACK": "16777216",
    }
    env.pop("WARZONE_PVP_ATTACK_MODEL", None)
    print(f"Бот атакует базу «{name}»…", flush=True)
    result = subprocess.run(
        [binary, "--test-bot-attack", account], cwd=root, env=env, stdout=subprocess.PIPE, text=True
    )
    if result.returncode:
        raise SystemExit("Атака не завершена. Проверь сообщение сервера выше.")
    report = json.loads(result.stdout.strip().splitlines()[-1])
    print(f"Модель атаки — {report['model']}.")
    gold, fuel, steel = report["loot"]
    outcome = "Бот победил" if report["won"] else "База отбилась"
    print(f"{report['attacker']} → {report['defender']}. {outcome}. Бой №{report['id']}.")
    print(f"Добыча бота — {gold} золота, {fuel} топлива, {steel} стали.")
    print("Обнови игру и открой «Обороны».")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--origin", type=origin, default="http://127.0.0.1:8091")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--seed-only", action="store_true")
    mode.add_argument(
        "--ai-bases",
        action="store_true",
        help="create seven distinct local combat test bases; keep existing saves",
    )
    mode.add_argument(
        "--awards",
        action="store_true",
        help="simulate a league payout in a fresh temporary database",
    )
    mode.add_argument(
        "--bot-attack", metavar="ACCOUNT", help="attack a test base once with a random bot"
    )
    mode.add_argument(
        "--grant-awards", metavar="ACCOUNT", help="queue a league reward for a test account in --db"
    )
    mode.add_argument(
        "--grant-banknotes", metavar="ACCOUNT", help="queue banknotes for a test account"
    )
    mode.add_argument(
        "--grant-skalov",
        metavar="ACCOUNT",
        help="queue Sergeant Skalov once for a local test account",
    )
    mode.add_argument(
        "--grant-zombies",
        metavar="ACCOUNT",
        help="queue one Zombie and one Fast Zombie together for a local test account",
    )
    parser.add_argument(
        "--db",
        default=os.environ.get("PGDATABASE"),
        help="local PostgreSQL test database, defaults to PGDATABASE",
    )
    mode.add_argument(
        "--telegram-code",
        metavar="ACCOUNT",
        help="simulate bot delivery using a named fixture or new for a fresh account",
    )
    mode.add_argument(
        "--friend-bot",
        choices=("request", "accept", "decline", "list", "requests", "remove"),
        help="send a simulated Telegram friendship update to the local test API",
    )
    parser.add_argument("--as", dest="actor", help="test account nickname or base code")
    parser.add_argument("--peer", help="other player's nickname or base code for --friend-bot")
    parser.add_argument("--link", help="the link shown in «Открыть Telegram»")
    parser.add_argument("--amount", type=int, help="amount for --grant-banknotes")
    mode.add_argument(
        "--grant-land-compensation",
        metavar="ACCOUNT",
        help="queue the territory compensation popup on a local test account",
    )
    parser.add_argument(
        "--plots", type=int, default=2, help="eligible plots for --grant-land-compensation"
    )
    parser.add_argument("--league", choices=("bronze", "silver", "gold"), default="gold")
    parser.add_argument("--rank", type=int, default=1)
    args = parser.parse_args()
    if args.bot_attack is not None:
        bot_attack(args.db, args.bot_attack)
        return
    if args.ai_bases:
        if not args.db:
            parser.error("--ai-bases requires the API's separate local --db")
        api = args.origin + "/api/pvp"
        for name, nickname in AI_BASES.items():
            browser = login(api, name)
            me = request(browser, api + "/me")
            if not me.get("nickname"):
                request(browser, api + "/nickname", {"nickname": nickname})
            profile = request(browser, api + "/profile")
            units = {}
            for entity in profile["state"]["entities"].values():
                type_id = entity["type"]
                if 2000 <= type_id < 3000 and not entity.get("isDeleted"):
                    units[type_id] = units.get(type_id, 0) + 1
            print(
                f"{name}: {me.get('nickname') or nickname}, level {profile['state']['resources']['level']}, army {units}",
                flush=True,
            )
            request(browser, api + "/logout", {}, expected=204)
        expire_fixture_presence(args.db, AI_BASES)
        print("Ready. Login as ai-tester and search opponents; previous profiles were kept.")
        return
    if args.awards:
        check_awards()
        return
    if args.telegram_code:
        if not args.link:
            parser.error("--telegram-code requires --link")
        print(telegram_code(args.origin + "/api/pvp", args.link, args.telegram_code))
        return
    if args.friend_bot:
        if not args.db or not args.actor:
            parser.error("--friend-bot requires --db (or PGDATABASE) and --as")
        if args.friend_bot not in ("list", "requests") and not args.peer:
            parser.error("--friend-bot requires --peer for this action")
        test_friend_bot(args.origin + "/api/pvp", args.db, args.friend_bot, args.actor, args.peer)
        return
    if args.grant_land_compensation:
        if not args.db or not 1 <= args.plots <= 512:
            parser.error(
                "--grant-land-compensation requires a local test database and 1–512 eligible plots"
            )
        queue_test_grant(
            args.db, args.grant_land_compensation, args.league, 0, 0, land_plots=args.plots
        )
        return
    grant_account = (
        args.grant_awards or args.grant_banknotes or args.grant_skalov or args.grant_zombies
    )
    if grant_account:
        if args.grant_banknotes and args.amount is None:
            parser.error("--grant-banknotes requires --amount")
        if not args.grant_banknotes and args.amount is not None:
            parser.error("--amount is used only with --grant-banknotes")
        if not args.db:
            parser.error("Set PGDATABASE or pass --db for test grants")
        unit_id = 0
        if args.grant_skalov:
            unit_id = TEST_SKALOV
        elif args.grant_zombies:
            unit_id = TEST_ZOMBIE_PAIR
        queue_test_grant(
            args.db,
            grant_account,
            args.league,
            args.rank,
            args.amount,
            unit_id,
        )
        return
    if not args.seed_only and not args.db:
        parser.error(
            "Full smoke testing requires --db with the same separate test PostgreSQL database as the API"
        )
    api = args.origin + "/api/pvp"
    request(game_browser(api), api + "/profile", expected=401)
    request(build_opener(), api + "/telegram/webhook", {}, expected=401)
    sessions = []
    for name in ACCOUNTS:
        if not args.seed_only and name == "delta":
            check_battle(api, *sessions[:2])
        browser = login(api, name)
        account = request(browser, api + "/me")
        assert not account["needs_telegram"]
        profile = request(browser, api + "/profile")
        if not args.seed_only and name in TEST_BUILDINGS:
            completed = {
                e["type"]
                for e in profile["state"]["entities"].values()
                if e["state"] == 3 and not e["isDeleted"]
            }
            assert TEST_BUILDINGS[name] <= completed
        print(f"{name} · level {profile['state']['resources']['level']}", flush=True)
        sessions.append(browser)
    if not args.seed_only:
        check_rotation(api, sessions[-1])
    for browser in sessions:
        request(browser, api + "/logout", {}, expected=204)
        request(browser, api + "/me", expected=401)


if __name__ == "__main__":
    main()
