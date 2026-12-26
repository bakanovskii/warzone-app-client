"""Deployment controls for a fixed geometric exposure budget."""

import unittest

import numpy as np

if __package__:
    from . import raid_landing_cover as cover
    from .test_raid_attack_deploy import roster
else:
    import raid_landing_cover as cover
    from test_raid_attack_deploy import roster


class CoverTests(unittest.TestCase):
    def test_stationary_cap_and_roster_order(self):
        before = roster()
        rows = cover.candidates(before)
        self.assertEqual(rows["cover"], cover.deploy.formations(before)["cover"])

        def risk(cell):
            return sum(
                t["gun"]
                for t in before["targets"]
                if t["min"]
                <= max(abs(a - b) for a, b in zip(cell, t["cell"], strict=True))
                <= t["range"]
            )

        for name in ["focus", "pressure"]:
            cells = rows[name]
            self.assertEqual(len(set(map(tuple, cells))), len(before["roster"]))
            for old, new in zip(rows["cover"], cells, strict=True):
                self.assertIn(new, before["cells"])
                self.assertLessEqual(risk(new), risk(old))
        before["cells"].reverse()
        self.assertEqual(cover.candidates(before), rows)

    def test_no_spare_cell_and_no_damage(self):
        r = roster()
        r["cells"] = r["cells"][:2]
        for u in r["roster"]:
            u["hits"] = [0, 0]
        for t in r["targets"]:
            t.update(gun=0, eligible=False)
        out = cover.candidates(r)
        self.assertEqual(out["cover"], out["focus"])
        self.assertEqual(out["cover"], out["pressure"])

    def test_agreement_is_on_improving_the_same_alternative(self):
        self.assertEqual(
            cover.decide([[1, 2, 4], [1, 3, 2]]), dict(alternative=2, free=2, agreed=2)
        )
        self.assertEqual(
            cover.decide([[2, 1, 7], [2, 3, 1]]), dict(alternative=2, free=2, agreed=0)
        )
        self.assertEqual(
            cover.decide([[2, 2, 1], [2, 2, 1]]), dict(alternative=1, free=0, agreed=0)
        )
        for scores in [[], [[1, 2]], [[1], [2]], [[1, 2], [2, np.nan]]]:
            with self.assertRaises(ValueError):
                cover.decide(scores)
