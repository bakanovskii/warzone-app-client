"""Replayed compact heads must project onto the exact full menu."""

import sys
import unittest
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_spatial_targets import paired_targets
from tools.ai.test_raid_policy_depth import root


def export():
    board = dict(
        schema="raid-attack-phase-v1",
        side="attack",
        actions=[[2, 1, 0, i % 10, i // 10] for i in range(100)],
        cost=[1] * 100,
    )
    return dict(root(32), state_digest="a" * 64, phase_input=board)


class SpatialTargets(unittest.TestCase):
    def test_fill_unvisited_without_moving_ids(self):
        sample = paired_targets(export(), root(32), root(256))
        self.assertEqual(sample["chosen"], 99)
        self.assertEqual(sample["short"], [32] + [0] * 99)
        self.assertEqual(sample["deep"], [0] * 10 + [256] + [0] * 89)
        self.assertEqual(sample["input"], export()["phase_input"])
        self.assertFalse(set(sample["input"]) & {"chosen", "deep", "short"})

    def test_reject_stale_control_even_when_the_shape_matches(self):
        for change in (
            dict(chosen=8),
            dict(visits=[0, 32] + [0] * 47),
            dict(state_digest="b" * 64),
            dict(ply=8),
            dict(phase_input=None),
        ):
            with self.assertRaises(ValueError):
                paired_targets(dict(export(), **change), root(32), root(256))

    def test_reject_partial_or_defensive_menu(self):
        for change in (dict(cost=[1] * 49), dict(actions=[]), dict(side="defence")):
            row = export()
            row["phase_input"].update(change)
            with self.assertRaises(ValueError):
                paired_targets(row, root(32), root(256))


if __name__ == "__main__":
    unittest.main()
