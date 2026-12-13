"""Static checks for raid deployment features. No replay archive or game pack required."""

import copy
import math
import unittest

from raid_deployment_features import features

BOARD = {"fog": [16, 16, 24, 24]}


def unit(x, y, own=True, **overrides):
    u = dict(kind="unit", x=x, y=y, own=own, enemy=not own, hp=10, attack=2, distance=2, speed=2)
    return {**u, **overrides}


def building(x, y, type_code=1000, **overrides):
    u = dict(kind="building", id=type_code, x=x, y=y, hp=30, attack=0, distance=0)
    return {**u, **overrides}


def vector(*units, mission=BOARD):
    return features(mission, dict(units=units))


class DeploymentTests(unittest.TestCase):
    def test_fixed_finite_schema_when_targets_or_armies_are_absent(self):
        empty = vector()
        self.assertEqual(len(empty), 53)
        for v in (empty, vector(unit(18, 18)), vector(building(20, 20))):
            self.assertEqual(tuple(v), tuple(empty))
            self.assertTrue(all(isinstance(x, float) and math.isfinite(x) for x in v.values()))
            self.assertEqual(v["mutual_active"], 0)
            self.assertEqual(v["army_spread"], 0)
            self.assertEqual(v["incoming_pressure"], 0)

    def test_determinism_and_no_labels_or_identifiers(self):
        position = dict(units=[unit(20, 20), unit(30, 30), unit(22, 21, False), building(23, 23)])
        before = copy.deepcopy(position)
        expected = features(BOARD, position)
        self.assertEqual(position, before)
        self.assertEqual(expected, features(BOARD, position))
        changed = dict(
            units=[
                dict(u, uid=str(i), profile="unused")
                for i, u in enumerate(reversed(position["units"]))
            ],
            log=["unused"],
            pvp=dict(stars=3),
            family="abc",
            raid=123,
            result="win",
            deployment_geometry="split",
        )
        mission = dict(BOARD, opponent={"id": 123}, title="unused", mission_id="abc")
        self.assertEqual(expected, features(mission, changed))

    def test_oriented_even_headquarters_and_eligible_buildings(self):
        hq = building(24, 22, w=4, h=2, direction="se")
        excluded = [
            building(27 + i, 27, code)
            for i, code in enumerate((3001, 3002, 3010, 3011, 1026, 1028))
        ]
        v = vector(unit(20, 22), hq, *excluded, building(21, 21, 1007, damaged=True))
        self.assertEqual(v["scoring_count"], 1)
        self.assertEqual(v["hq_min_distance"], 2)
        self.assertEqual(v["hq_active"], 1)
        self.assertAlmostEqual(v["hq_pressure"], 2 / 30)
        turn = vector(unit(20, 22), dict(hq, direction="sw"))
        self.assertEqual(turn["hq_min_distance"], 3)
        self.assertEqual(turn["hq_active"], 0)
        self.assertEqual(turn["hq_mean_moves"], 0.5)

    def test_square_distance_and_density_change_with_deployment(self):
        a, b = unit(20, 20), unit(22, 23)
        close = vector(a, b, building(25, 21))
        split = vector(a, dict(b, x=35), building(25, 21))
        self.assertEqual(close["army_spread"], 3)
        self.assertEqual(split["army_diameter"], 15)
        self.assertEqual(close["army_close_share"], 1)
        self.assertEqual(split["army_close_share"], 0)
        self.assertGreater(split["hq_mean_distance"], close["hq_mean_distance"])
        self.assertEqual(close["army_hp"], split["army_hp"])

    def test_charge_requires_free_landing_and_respects_map_offsets(self):
        lane = {"fog": [16, 16, 5, 1]}
        for own in (True, False):
            a = unit(16, 16, own, ability=10, distance=1, speed=3)
            b = unit(20, 16, not own)
            key = "army" if own else "guard"
            open_lane = vector(a, b, mission=lane)
            self.assertEqual(open_lane[key + "_active"], 1)
            self.assertEqual(open_lane[key + "_direct"], 0)
            for obstacle in (
                dict(obstacles=[dict(x=2, y=0)]),
                dict(map_data=[[18, 16, 7000]]),
                dict(locked=[[], [], [0, 1]]),
            ):
                self.assertEqual(vector(a, b, mission={**lane, **obstacle})[key + "_active"], 0)
            light = unit(18, 16, own, attack=0)
            self.assertEqual(vector(a, b, light, mission=lane)[key + "_active"], 1)
            self.assertEqual(
                vector(dict(a, heavy=True), b, light, mission=lane)[key + "_active"], 0
            )
            self.assertEqual(vector(a, b, dict(light, x=19), mission=lane)[key + "_active"], 0)

    def test_direct_support_plus_at_most_one_charge_per_target(self):
        target = unit(25, 25, False, hp=15)
        actor = unit(24, 25, ability=11, attack=2)
        charger = unit(22, 25, ability=10, attack=5, speed=2, distance=1)
        v = vector(target, actor, charger, dict(charger, y=26, attack=7))
        self.assertEqual(v["army_active"], 3)
        self.assertEqual(v["army_direct"], 1)
        self.assertEqual(v["army_targets"], 1)
        self.assertEqual(v["army_kills"], 0)
        self.assertAlmostEqual(v["army_pressure"], (2 * 2 + 7) / 15)
        self.assertEqual(vector(dict(target, heavy=True), actor)["army_pressure"], 2 / 15)
        self.assertEqual(
            vector(dict(target, ability=7), dict(actor, ability=0, attack=3))["army_pressure"],
            2 / 15,
        )

    def test_towers_contribute_to_incoming_pressure_but_not_mobile_contact(self):
        army = [unit(20, y, hp=3) for y in (20, 21, 22)]
        defence = [unit(22, y, False) for y in (20, 21)]
        tower = building(20, 24, 1021, distance=4, attack=2, appropriate=True)
        v = vector(*army, *defence, tower)
        self.assertEqual(v["guard_active"], 2)
        self.assertEqual(v["mutual_active"], 2)
        self.assertEqual(v["hot"], 0)
        self.assertEqual(vector(*army, *defence, unit(22, 22, False))["hot"], 1)
        v = vector(*army, tower)
        self.assertEqual(v["guard_pressure"], 0)
        self.assertEqual(v["incoming_pressure"], 2 / 3)
        self.assertEqual(v["exposed_share"], 1)
        v = vector(*army, dict(tower, attack=20))
        self.assertEqual(v["incoming_pressure"], 1)
        self.assertEqual(v["threatened_losses"], 3)
        self.assertEqual(vector(*army, dict(tower, appropriate=False))["incoming_pressure"], 0)


if __name__ == "__main__":
    unittest.main()
