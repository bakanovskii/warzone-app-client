"""Prefix extraction must not read the final outcome or future actions."""

import copy
import math
import unittest

from raid_prefix_features import features

START = dict(
    units=[
        dict(kind="unit", own=True, hp=10, attack=3, ability=11, x=10, y=20),
        dict(kind="unit", enemy=True, hp=9, attack=2, x=14, y=20),
        dict(kind="building", id=1000, hp=30, x=20, y=20, w=4, h=2, direction="se"),
        dict(kind="decor", id=3001, hp=2, x=15, y=15),
        dict(kind="building", id=1021, hp=12, attack=1, x=21, y=22),
    ]
)


def step(ply, action, hp=30, stars=0):
    return dict(
        ply=ply,
        side="attack" if ply % 2 else "defence",
        action=action,
        headquarters_hp=hp,
        stars=stars,
    )


def hit(i, j):
    return dict(shot=dict(actor=i, target=j))


class PrefixTests(unittest.TestCase):
    def test_cutoff_and_no_metadata_leakage(self):
        event = step(1, hit(0, 1))
        baseline = features(START, [event], 1)
        enriched = dict(
            event, payout={"stars": 3}, plans=[{}], baseline="finish", attack_memory=dict(health=81)
        )
        altered = dict(START, result="won", log=["hidden"], pvp=dict(stars=2), family="xyz")
        self.assertEqual(features(altered, [enriched, step(2, "hold", None, 3)], 1), baseline)

        def guarded():
            yield event
            raise AssertionError("read beyond cutoff")

        self.assertEqual(features(START, guarded(), 1), baseline)
        blank = features(START, guarded(), 0)
        self.assertEqual(tuple(blank), tuple(baseline))
        self.assertTrue(
            all(
                k.startswith("early_") and isinstance(v, float) and v == 0 for k, v in blank.items()
            )
        )

    def test_rules_trace_uses_absolute_ply_numbers(self):
        moves = [step(1, hit(0, 1)), step(3, hit(0, 2), 8, 1), step(5, "finish", None, 3)]
        v = features(START, moves, 2)
        self.assertEqual(v, features(START, moves[:1], 2))
        self.assertEqual(v["early_last_ply"], 1)
        self.assertEqual(v["early_stars"], 0)
        self.assertEqual(v["early_hq_damage"], 0)
        self.assertEqual(v["early_defence_turns"], 0)
        v = features(START, moves, 4)
        self.assertEqual(v["early_first_star"], 3)
        self.assertEqual(v["early_hq_damage"], 22)
        self.assertEqual(v["early_attack_late_hits"], 1)
        self.assertEqual(v["early_finish"], 0)

    def test_travel_and_observed_hq_health(self):
        moves = [
            step(1, dict(move=dict(actor=0, cell=[13, 20]))),
            step(2, "hold"),
            step(3, dict(charge=dict(actor=0, target=2, cell=[17, 20])), None, 1),
        ]
        before = copy.deepcopy((START, moves))
        v = features(START, moves, 3)
        self.assertEqual((START, moves), before)
        self.assertEqual(v["early_attack_travel"], 7)
        self.assertEqual(v["early_hq_approach"], 7)
        self.assertEqual(v["early_attack_close_hits"], 1)
        self.assertEqual(v["early_defence_holds"], 1)
        self.assertEqual(v["early_hq_down"], 1)
        self.assertEqual(v["early_hq_damage"], 30)
        self.assertEqual(v["early_first_hq_hit"], 3)

    def test_contact_estimates_are_capped_by_target_hp(self):
        moves = [step(1, hit(0, 1)), step(2, hit(1, 0)), step(3, hit(0, 1))]
        v = features(START, moves, 3)
        self.assertEqual(v["early_attack_pressure_est"], 1)
        self.assertEqual(v["early_attack_unit_damage_est"], 9)
        self.assertEqual(v["early_attack_unit_losses_est"], 1)
        self.assertEqual(v["early_attack_repeat_target"], 1)
        self.assertEqual(v["early_attack_max_focus"], 2)
        self.assertEqual(v["early_defence_pressure_est"], 0.2)
        self.assertEqual(v["early_exchange"], 1)
        self.assertEqual(features(START, moves, 1)["early_attack_unit_damage_est"], 6)

    def test_target_types_finish_and_missing_headquarters(self):
        moves = [
            step(1, hit(0, 3)),
            step(3, hit(0, 4)),
            step(5, "finish"),
            step(7, hit(0, 2), None, 3),
        ]
        v = features(START, moves, 9)
        self.assertEqual(v["early_finish"], 1)
        self.assertEqual(v["early_scoring_targets"], 1)
        self.assertEqual(v["early_obstruction_hits"], 1)
        self.assertEqual(v["early_tower_hits"], 1)
        self.assertEqual(v["early_last_ply"], 5)
        empty = features(dict(units=[]), [], 12)
        self.assertEqual(tuple(v), tuple(empty))
        self.assertTrue(all(map(math.isfinite, empty.values())))

    def test_invalid_cutoff_order_and_indices(self):
        for limit in (-1, True, 1.5):
            with self.assertRaises(ValueError):
                features(START, [], limit)
        for events in [
            [step(1, hit(0, -1))],
            [step(1, hit(9, 1))],
            [step(1, "hold"), step(1, "hold")],
        ]:
            with self.assertRaises(ValueError):
                features(START, events, 3)


if __name__ == "__main__":
    unittest.main()
