"""Rules, source and opponent coverage in the autonomous raid learner."""

import sys
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import Mock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.decks import check_card, current_start
from tools.ai.raid_flow.plans import depth_round, fresh_panel


def deployment():
    return dict(
        family="test",
        raid=1,
        split="train",
        placement="real",
        bot=False,
        mission=dict(title="", opponent=dict(name=""), mission="online_raid", triggers=[]),
        position=dict(
            mission="online_raid",
            phase="battle",
            result=None,
            energy=0,
            pvp=dict(
                messages=[],
                attackers=[],
                intro=14,
                destruction_percent=50,
                headquarters_destroyed=False,
            ),
            log=[],
            queue=[],
            pending_deaths=[],
            triggers=[],
            unit_balance_v2=True,
            unit_balance_v3=True,
            units=[
                dict(id=1000, own=False, uid="unit_000001", hp=1, pending=False),
                dict(id=2112, own=True, uid="unit_000002", hp=1, pending=False, speed=2),
                dict(
                    id=1022, own=False, uid="unit_000003", hp=1, pending=False, distance=3, attack=0
                ),
                dict(id=1040, own=False, uid="unit_000004", hp=1, pending=False),
            ],
        ),
    )


class Domains(unittest.TestCase):
    def test_rebuild_operates_on_a_copy_and_preserves_construction_state(self):
        source = deployment()
        card = current_start(source)
        self.assertEqual(source, deployment())
        self.assertEqual(card, current_start(card))
        units = card["position"]["units"]
        self.assertEqual((units[1]["speed"], units[2]["distance"], units[2]["attack"]), (3, 4, 0))
        with self.assertRaises(ValueError):
            check_card(card, "train", balance=4)
        with self.assertRaises(ValueError):
            check_card(card, "valid", balance=5)

    def test_reject_stale_rules_before_replay(self):
        c = deployment()
        c.update(placement="empirical", bot=True)
        p = c["position"]
        p["units"].pop()
        p["unit_balance_v4"] = True
        p["units"][1]["speed"] = 3
        check_card(c, "train", balance=4)
        with self.assertRaises(ValueError):
            check_card(c, "train", balance=5)
        p["unit_balance_v5"] = True
        with self.assertRaises(ValueError):
            check_card(c, "train", balance=5)
        with self.assertRaises(ValueError):
            current_start(c)

    def test_anonymous_deployment_only(self):
        for field in ("metadata", "messages", "reference", "midgame"):
            card = deployment()
            if field == "metadata":
                card["steps"] = []
            if field == "messages":
                card["position"]["pvp"]["messages"].append("x")
            if field == "reference":
                card["position"]["units"][0]["uid"] = "not-aliased"
            if field == "midgame":
                card["position"]["phase"] = "finished"
            with self.subTest(field=field), self.assertRaises(ValueError):
                current_start(card)

    def test_every_depth_has_its_own_balanced_rotation(self):
        schedule = [2, 2, 2, 5]
        actors = list(range(16))
        decks = Mock(steps=128)
        decks.get.side_effect = lambda split, i: [(i, n) for n in range(22)]
        counts = {2: Counter(), 5: Counter()}
        for i in range(1, 65):
            depth = schedule[(i - 1) % 4]
            turn = depth_round(schedule, i)
            panel = fresh_panel(decks, i, ["self", "leaf"], actors, turn)
            self.assertEqual(panel, fresh_panel(decks, i, ["self", "leaf"], actors, turn))
            self.assertEqual(len({t["card"] for t in panel}), 22)
            self.assertEqual(sum(t["card"][0] == 2 * i for t in panel), 11)
            external = [t["actor"] for t in panel[1::2]]
            self.assertEqual(len(set(external)), 11)
            counts[depth].update(external)
        self.assertEqual(counts[2], Counter(dict.fromkeys(actors, 33)))
        self.assertEqual(counts[5], Counter(dict.fromkeys(actors, 11)))
