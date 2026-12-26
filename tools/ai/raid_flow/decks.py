"""Bind all panel and training identities before any learning starts."""

import copy
import gzip
import json
from pathlib import Path

from ..prepare_raid_population import validate
from .store import digest, fingerprint, require

# Unit balance remains v5. In 0.7.4 a Hyena had to kill a squad to
# maneuver. From 0.7.5 each shooter can maneuver after any shot.
VEHICLES = 6
MANEUVER_AFTER_SHOT = 7
ARTILLERY = 2015
BALANCES = (4, 5, VEHICLES, MANEUVER_AFTER_SHOT)


def geometry(p):
    hq = next(t for t in p["units"] if not t["own"] and t["id"] == 1000)
    return fingerprint(
        sorted(
            {
                (u["id"], int(u["x"]) - int(hq["x"]), int(u["y"]) - int(hq["y"]), u["w"], u["h"])
                for u in p["units"]
                if not u["own"]
                and u["kind"] in ("building", "decor")
                and u["id"] not in {3001, 3002, 3010, 3011, 1026, 1028}
            }
        )
    )


def _deployment_rules(p):
    v5 = p.get("unit_balance_v5", False)
    vehicle = p.get("vehicle_skills", False)
    after_shot = p.get("maneuver_after_shot", False)
    require(
        type(v5) is bool
        and type(vehicle) is bool
        and type(after_shot) is bool
        and (not after_shot or vehicle)
        and p.get("artillery_blind", False) is vehicle
        and (not vehicle or v5)
        and p.get("maneuver") is None
        and p.get("maneuver_queue", []) == []
        and all(
            u.get("artillery_blind", False) is (vehicle and u["id"] == ARTILLERY)
            for u in p["units"]
        ),
        "Mixed vehicle rules or pending maneuver",
    )
    if vehicle:
        return MANEUVER_AFTER_SHOT if after_shot else VEHICLES
    return 5 if v5 else 4


def check_card(c, split, *, balance=None):
    """Unspecified rules are for reading old archives. A live run pins one version."""
    p, m = c["position"], c["mission"]
    real = c["placement"] == "real"
    version = _deployment_rules(p)
    v5 = p.get("unit_balance_v5", False)
    require(
        (balance is None or balance == version) and (not real or v5),
        "Unexpected combat balance",
    )
    require(
        c["split"] == split
        and type(c["bot"]) is bool
        and (real or (c["bot"] and c["placement"] == "empirical"))
        and not m["opponent"]["name"]
        and not m.get("title")
        and not p["pvp"]["messages"]
        and p["result"] is None
        and p["unit_balance_v4"] is True
        and (not v5 or (p.get("unit_balance_v2") is True and p.get("unit_balance_v3") is True))
        and c["family"]
        and all(
            (v5 or u["id"] != 1040)
            and (u["id"] != 2112 or u["speed"] == 3)
            and (u["id"] != 1022 or u["distance"] == (4 if v5 else 3))
            for u in p["units"]
        ),
        "Unexpected layout, split or balance",
    )
    if real:
        require(
            c.keys() <= {"position", "mission", "family", "raid", "bot", "placement", "split"}
            and type(c.get("raid")) is int,
            "Unexpected real start metadata",
        )
        validate(p, m)


def current_start(card, *, balance=5):
    """Rebuild only a deployment, never inherit targets or recorded continuations.

    Since v3 the two materialised unit changes are zombie speed and cannon range.
    Match Battle::unit_balance and unit_distance for subsequent reinforcements too.
    """
    out = copy.deepcopy(card)
    p = out["position"]
    require(balance in (5, VEHICLES, MANEUVER_AFTER_SHOT), "Unknown deployment version")
    require(
        p.get("unit_balance_v2") is True
        and p.get("unit_balance_v3") is True
        and p.get("phase") == "battle"
        and not p.get("log")
        and not p.get("queue")
        and not p.get("pending_deaths"),
        "Expected an initial deployment from v3 or later",
    )
    v4, v5 = (p.get(k, False) for k in ("unit_balance_v4", "unit_balance_v5"))
    require(type(v4) is bool and type(v5) is bool and (v4 or not v5), "Inconsistent rules")
    require(_deployment_rules(p) <= balance, "Cannot downgrade deployment rules")
    if balance >= VEHICLES:
        p.update(vehicle_skills=True, artillery_blind=True)
    if balance == MANEUVER_AFTER_SHOT:
        p["maneuver_after_shot"] = True
    for u in p["units"]:
        if balance >= VEHICLES:
            if u["id"] == ARTILLERY:
                u["artillery_blind"] = True
            else:
                u.pop("artillery_blind", None)
        if u["id"] == 2112:
            require(u["speed"] == (3 if v4 else 2), "Unexpected zombie speed")
            u["speed"] = 3
        if u["id"] == 1022:
            require(u["distance"] == (4 if v5 else 3), "Unexpected cannon range")
            u["distance"] = 4
    p.update(unit_balance_v4=True, unit_balance_v5=True)
    check_card(out, card["split"], balance=balance)
    return out


class Decks:
    geometry = staticmethod(geometry)
    blocks = 26

    def __init__(self, root, steps, registry, history, *, balance=None):
        self.root = Path(root)
        self.steps = steps
        self.registry = registry
        require(balance is None or balance in BALANCES, "Unknown combat balance")
        self.balance = balance
        require(type(steps) is int and steps > 0, "Invalid training horizon")
        self.train = set()
        self.archive = {}
        self.identities = {}
        seen = set()
        layouts = set()

        def admit(f, g, split):
            require(f and f not in seen and g not in layouts, "Repeated family or map geometry")
            seen.add(f)
            layouts.add(g)
            self.identities[f] = [g, split]
            if split == "train":
                self.train.add(f)

        for t in history:
            check_card(t["card"], "train", balance=self.balance)
            f = t["card"]["family"]
            admit(f, geometry(t["card"]["position"]), "train")
            self.archive[f] = self.identities[f]
        for split, n, size in [
            ("valid", self.blocks, 58),
            ("train", steps, 22),
            ("tune", 2 * ((steps + 7) // 8) + 2, 29),
        ]:
            for i in range(1, n + 1):
                meta = self.meta(f"{split}{i}")
                require(meta["split"] == split and len(meta["families"]) == size, "Wrong panel")
                for f, g in zip(meta["families"], meta["geometry"], strict=True):
                    admit(f, g, split)

    def meta(self, tag):
        raw = (self.root / (tag + ".json")).read_bytes()
        require(digest(raw) == self.registry[tag], "Changed card schedule")
        return json.loads(raw)

    def get(self, split, i):
        tag = f"{split}{i}"
        meta = self.meta(tag)
        raw = (self.root / (tag + ".gz")).read_bytes()
        require(digest(raw) == meta["sha256"], "Changed deck")
        rows = [json.loads(line) for line in gzip.decompress(raw).splitlines()]
        for c, f, g in zip(rows, meta["families"], meta["geometry"], strict=True):
            check_card(c, split, balance=self.balance)
            require(c["family"] == f and geometry(c["position"]) == g, "Mismatched card")
        return rows
