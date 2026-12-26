"""Fresh vehicle deployments and migration of a guarded student."""

import copy
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import defence_guard, guard_replay, sampling, vehicle_transfer
from tools.ai.raid_flow.decks import (
    MANEUVER_AFTER_SHOT,
    VEHICLES,
    check_card,
    current_start,
    geometry,
)
from tools.ai.raid_flow.store import Store
from tools.ai.test_raid_domains import deployment


def card_for(index):
    card = deployment()
    card.update(family=str(index), placement="empirical", bot=True)
    p = card["position"]
    p["units"][0].update(x=10, y=8, w=3, h=4, kind="building")
    p["units"][2].update(x=index, y=10, w=1, h=1, kind="building")
    p["units"].pop()
    p["units"].append(dict(own=True, id=2015))
    return current_start(card)


class Rules(unittest.TestCase):
    def test_hyena_upgrade_preserves_the_original_deployment(self):
        for source in (deployment(), card_for(0)):
            old = current_start(source, balance=VEHICLES)
            new = current_start(old, balance=MANEUVER_AFTER_SHOT)
            self.assertNotIn("maneuver_after_shot", old["position"])
            self.assertIs(new["position"]["maneuver_after_shot"], True)
            self.assertEqual(new, current_start(source, balance=MANEUVER_AFTER_SHOT))
            self.assertEqual(new, current_start(new, balance=MANEUVER_AFTER_SHOT))
            self.assertEqual(new["position"]["units"], old["position"]["units"])
            check_card(old, "train", balance=VEHICLES)
            check_card(new, "train", balance=MANEUVER_AFTER_SHOT)
            with self.assertRaises(ValueError):
                check_card(old, "train", balance=MANEUVER_AFTER_SHOT)
            with self.assertRaises(ValueError):
                check_card(new, "train", balance=VEHICLES)
            with self.assertRaises(ValueError):
                current_start(new, balance=VEHICLES)

    def test_hyena_upgrade_rejects_mixed_flags_and_pending_shooters(self):
        for changes in (
            dict(maneuver_after_shot=1),
            dict(maneuver_after_shot=True, vehicle_skills=False, artillery_blind=False),
            dict(maneuver="unit_000002"),
            dict(maneuver_queue=["unit_000002"]),
            dict(maneuver="", maneuver_queue=[]),
        ):
            card = current_start(card_for(0), balance=MANEUVER_AFTER_SHOT)
            card["position"].update(changes)
            with self.subTest(changes=changes):
                with self.assertRaises(ValueError):
                    check_card(card, "train")
                with self.assertRaises(ValueError):
                    current_start(card, balance=MANEUVER_AFTER_SHOT)

    def test_strict_separation_and_legacy_deployment(self):
        old = card_for(0)
        new = current_start(old, balance=VEHICLES)
        self.assertEqual(new, current_start(new, balance=VEHICLES))
        self.assertNotIn("vehicle_skills", old["position"])
        self.assertEqual(geometry(new["position"]), geometry(old["position"]))
        self.assertEqual(
            [u.get("artillery_blind", False) for u in new["position"]["units"]],
            [False, False, False, True],
        )
        for card, version in ((old, VEHICLES), (new, 5)):
            with self.assertRaises(ValueError):
                check_card(card, "train", balance=version)
        for index in (0, -1):
            invalid = copy.deepcopy(new)
            invalid["position"]["units"][index]["artillery_blind"] = index == 0
            with self.assertRaises(ValueError):
                check_card(invalid, "train", balance=VEHICLES)

    def test_real_start_schema_and_no_partial_volley(self):
        card = deployment()
        card["position"]["units"][1]["id"] = 2015
        fresh = current_start(card, balance=VEHICLES)
        check_card(fresh, "train", balance=VEHICLES)
        for name, value in (
            ("maneuver", "unit_000002"),
            ("maneuver_queue", ["unit_000002"]),
            ("log", [{}]),
            ("vehicle_skills", 1),
            ("artillery_blind", "yes"),
        ):
            broken = copy.deepcopy(card)
            broken["position"][name] = value
            with self.assertRaises(ValueError):
                current_start(broken, balance=VEHICLES)


class Transfer(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.previous = source = Store(Path(tmp.name) / "old")
        self.store = Store(Path(tmp.name) / "new")
        self.decks = SimpleNamespace(balance=VEHICLES, identities={}, train=set(), archive={})
        weights = [source.put(bytes([i])) for i in range(5)]
        safety = defence_guard.state(weights[2:])
        memory = []
        self.exclusions = {}
        for i in range(3):
            c = card_for(i)
            f = c["family"]
            self.exclusions[f] = [geometry(c["position"]), "train"]
            memory.append(dict(family=f, card=source.put_json(c), last=1, visits=2, difficulty=0.5))
            entry = dict(card=c, actor=weights[:2], rescue_reply=2)
            safety["wins"].append(source.put_json(entry))
        self.last = dict(
            memory=source.put_json(memory),
            version=4,
            safety=safety,
            guard_check="obsolete",
            next_pairs={"pairs": "obsolete"},
        )
        self.entries = vehicle_transfer.prepare(self.store, source, self.last)
        games = [dict(stop="terminal", stars=i, digest=str(i)) for i in (0, 1, 3)]
        self.proof = vehicle_transfer.evidence("engine", self.last, self.entries, games)

    def migrate(self):
        return vehicle_transfer.transfer(
            self.store, self.decks, self.previous, self.exclusions, self.last, "engine", self.proof
        )

    def test_only_replayed_wins_and_fresh_training_cards(self):
        first = self.last["safety"]["wins"][0]
        self.last.update(win_review=[first], scheduled_wins=[dict(entry=first, age=1)])
        self.proof = vehicle_transfer.evidence(
            "engine", self.last, self.entries, self.proof["games"]
        )
        seed = self.migrate()
        self.assertEqual(self.decks.train, {"0", "1", "2"})
        self.assertEqual(seed["safety"]["defence"], self.last["safety"]["defence"])
        [win] = seed["safety"]["wins"]
        self.assertNotIn("rescue_reply", self.store.json(win))
        self.assertEqual(len(seed["win_review"]), 2)
        self.assertEqual(len(seed["safety"]["limits"]), 1)
        self.assertEqual(seed["rehearsal"], [])
        self.assertNotIn("next_pairs", seed)
        self.assertNotIn("guard_check", seed)
        self.assertNotIn("scheduled_wins", seed)
        for item in self.store.json(seed["memory"]):
            self.assertEqual(item["last"], -3)
            check_card(self.store.json(item["card"]), "train", balance=VEHICLES)

    def test_wrong_worker_incomplete_panel_and_bad_terminal(self):
        original = self.proof
        for key in ("worker", "checkpoint", "panel"):
            self.proof = dict(original, **{key: "other"})
            with self.assertRaises(ValueError):
                self.migrate()
        self.proof = dict(original, games=original["games"][:-1])
        with self.assertRaises(ValueError):
            self.migrate()
        self.proof = copy.deepcopy(original)
        self.proof["games"][0]["stop"] = "repetition"
        with self.assertRaises(ValueError):
            self.migrate()

    def test_hyena_transfer_rechecks_the_previous_guard_under_new_rules(self):
        with self.assertRaises(ValueError):
            vehicle_transfer.prepare(
                self.store, self.previous, self.last, balance=MANEUVER_AFTER_SHOT
            )
        previous = self.store
        last = dict(self.migrate(), version=1)
        store = Store(previous.path.parent / "hyena")
        decks = SimpleNamespace(balance=MANEUVER_AFTER_SHOT, identities={}, train=set(), archive={})
        entries = vehicle_transfer.prepare(store, previous, last, balance=decks.balance)
        self.assertEqual(len(entries), 2)
        for entry in entries:
            check_card(entry["card"], "train", balance=decks.balance)
        games = [dict(stop="terminal", stars=i, digest=str(i)) for i in (1, 0)]
        proof = vehicle_transfer.evidence("next", last, entries, games)
        old_panel = [previous.json(k) for k in last["safety"]["wins"] + last["safety"]["limits"]]
        stale = vehicle_transfer.evidence("next", last, old_panel, games)
        args = store, decks, previous, self.exclusions, last, "next"
        with self.assertRaisesRegex(ValueError, "Wrong vehicle replay"):
            vehicle_transfer.transfer(*args, stale)
        seed = vehicle_transfer.transfer(*args, proof)
        self.assertEqual(store.json(seed["win_review"][0]), entries[0])
        self.assertEqual(store.json(seed["safety"]["wins"][0]), entries[1])
        for row in store.json(seed["memory"]):
            check_card(store.json(row["card"]), "train", balance=MANEUVER_AFTER_SHOT)


class HyenaQueues(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.previous = src = Store(Path(tmp.name) / "old")
        self.store = Store(Path(tmp.name) / "new")
        self.decks = SimpleNamespace(
            balance=MANEUVER_AFTER_SHOT, identities={}, train=set(), archive={}
        )
        weights = [src.put(bytes([i])) for i in range(7)]
        self.extra_actor = weights[5:]
        safety = defence_guard.state(weights[2:5])
        self.exclusions = {}
        self.entries = []
        memory = []
        for i in range(13):
            c = current_start(card_for(i), balance=VEHICLES)
            self.exclusions[str(i)] = [geometry(c["position"]), "train"]
            memory.append(dict(family=str(i), card=src.put_json(c), last=1, visits=1, difficulty=1))
            self.entries.append(dict(card=c, actor=weights[:2], rescue_reply=3))
        wins = [src.put_json(e) for e in self.entries[:11]]
        safety.update(wins=wins, retry=wins[:8], deferred=wins[8:], anchor_cursor=4)
        other = src.put_json(dict(self.entries[1], actor=self.extra_actor))
        delayed = src.put_json(dict(self.entries[12], actor=self.extra_actor, line="stale"))
        self.last = dict(
            version=11,
            offset=441,
            memory=src.put_json(memory),
            safety=safety,
            win_review=[wins[0], other, src.put_json(self.entries[11])],
            scheduled_wins=[dict(age=445, entry=other), dict(age=451, entry=delayed)],
        )

    def migrate(self):
        entries = vehicle_transfer.prepare(
            self.store, self.previous, self.last, balance=self.decks.balance
        )
        games = [
            dict(stop="terminal", stars={0: 1, 9: 3}.get(i, 0), digest=str(i))
            for i in range(len(entries))
        ]
        proof = vehicle_transfer.evidence("next", self.last, entries, games)
        return vehicle_transfer.transfer(
            self.store, self.decks, self.previous, self.exclusions, self.last, "next", proof
        )

    def test_rechecked_holds_and_pending_opponents_survive_the_upgrade(self):
        seed = self.migrate()
        self.assertEqual(self.migrate(), seed)
        guard = seed["safety"]
        self.assertEqual(guard["retry"], guard["wins"][:8])
        self.assertEqual(guard["deferred"], guard["wins"][8:])
        self.assertEqual(len(guard["deferred"]), 1)
        self.assertEqual(guard["anchor_cursor"], 3)
        scheduled = seed["scheduled_wins"]
        self.assertEqual([r["age"] for r in scheduled], [445, 451])
        self.assertEqual(scheduled[0]["entry"], seed["win_review"][2])
        reviews = [self.store.json(k) for k in seed["win_review"]]
        self.assertEqual([e["card"]["family"] for e in reviews], ["0", "9", "1", "11"])
        self.assertEqual(reviews[2]["actor"], self.extra_actor)
        for key in guard["wins"] + seed["win_review"] + [r["entry"] for r in scheduled]:
            entry = self.store.json(key)
            self.assertEqual(set(entry), {"card", "actor"})
            check_card(entry["card"], "train", balance=MANEUVER_AFTER_SHOT)
            for ref in entry["actor"]:
                self.assertEqual(self.store.get(ref), self.previous.get(ref))

        snapshot = dict(seed, version=0, offset=452)
        picked, waiting, _ = guard_replay.select(
            self.store, snapshot, self.decks.train, [], [], [], []
        )
        self.assertEqual(picked[0]["card"]["family"], "1")
        self.assertIn(scheduled[0]["entry"], waiting)  # Same family, different attacker.
        refresh = sampling.long_refresh(self.store, self.store.json(seed["memory"]), snapshot, 1, 8)
        self.assertIn(
            ("12", self.extra_actor, "scheduled"), [(r["family"], a, k) for r, a, k in refresh]
        )

    def test_invalid_reviews_do_not_publish_training_families(self):
        entry = self.entries[0]
        for bad in (
            dict(entry, actor=self.extra_actor),
            dict(entry, actor=self.extra_actor[:1]),
            dict(entry, card=dict(entry["card"], split="valid")),
            dict(entry, card=dict(entry["card"], raid=9999)),
        ):
            self.last["win_review"] = [self.previous.put_json(bad)]
            with self.assertRaises(ValueError):
                self.migrate()
        self.last["win_review"] = []
        self.last["scheduled_wins"][0]["age"] = 453
        with self.assertRaisesRegex(ValueError, "Invalid win age"):
            self.migrate()
        self.assertEqual(self.decks.train, set())


if __name__ == "__main__":
    unittest.main()
