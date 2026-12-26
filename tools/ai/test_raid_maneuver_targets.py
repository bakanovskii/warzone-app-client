import sys
import unittest
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_maneuver_targets import maneuver_targets
from tools.ai.test_raid_attack_phase import board


def example():
    moves = ["hold", *[dict(move=dict(actor=0, cell=[18, y])) for y in (21, 20)]]
    branches = [
        dict(suffix=2, losses=[[1, 16]], result=None, followups={}),
        dict(
            suffix=2,
            losses=[],
            result=None,
            followups={"2": [0, dict(shot=dict(actor=4, target=1))]},
        ),
        dict(
            suffix=1,
            losses=[[1, 1]],
            result=None,
            followups={"2": [1, dict(charge=dict(actor=0, target=1, cell=[20, 19]))]},
        ),
    ]
    return dict(
        phase_input=board(True),
        actor=0,
        action=moves[1],
        selected=1,
        remaining=3,
        actions=moves,
        branches=branches,
    )


class ManeuverTests(unittest.TestCase):
    def test_followups_include_other_survivors_and_exclude_future_data_from_input(self):
        data = maneuver_targets(example())
        self.assertEqual(data["chosen"], 1)
        self.assertEqual(data["input"], board(True))
        self.assertEqual(
            data["labels"],
            [
                dict(lost=[1], damage=16, targets=[], lethal=[]),
                dict(lost=[], damage=0, targets=[2], lethal=[2]),
                dict(lost=[], damage=1, targets=[2], lethal=[]),
            ],
        )

    def test_reject_mixed_decisions(self):
        for change in (dict(remaining=1), dict(actor=1), dict(branches=[]), dict(selected=0)):
            with self.assertRaises(ValueError):
                maneuver_targets(dict(example(), **change))
        row = example()
        row["actions"][2]["move"]["cell"][0] += 1
        with self.assertRaisesRegex(ValueError, "destinations"):
            maneuver_targets(row)

    def test_reject_impossible_followups(self):
        for change in (
            dict(losses=[[5, 16]]),
            dict(losses=[[1, 17]]),
            dict(result="win"),
            dict(suffix=3),
        ):
            row = example()
            row["branches"][1].update(change)
            with self.assertRaises(ValueError):
                maneuver_targets(row)
