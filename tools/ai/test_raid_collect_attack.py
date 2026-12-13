import unittest
from collections import Counter

from collect_raid_attack import run
from train_raid_league_attack import branch_examples


class AttackCollectionTests(unittest.TestCase):
    def setUp(self):
        self.job = dict(family="map", defender="frozen", continuation="fixed", split="train")
        self.before = ["one", "two"]
        self.after = ["one", "two"]
        self.payout = 1
        self.exit = False

    def arena(self, turns, requests):
        (req,) = requests
        self.assertEqual(req["archived_budget"], 32)
        if "attack_trajectory_reference" in req:
            self.assertEqual(turns, 4)
            self.assertTrue(req["full_attack_trajectory"])
            step = dict(
                ply=2,
                chosen=1,
                actions=["finish", "left", "right"],
                visits=[1, 23, 8],
                inputs=[[float(i)] * 116 for i in range(3)],
                state_digest="a" * 64,
            )
            return [dict(raid=1, attack_trajectories=dict(archived_attack=[step]))]
        cfg = req["audit"]
        self.assertEqual(cfg["candidate"], cfg["reference"])
        alternative = "finish" if self.exit else "right"
        self.assertEqual(cfg["attack_probes"], [dict(ply=3, action=alternative)])

        def trace(prefix, last):
            return [
                dict(side="attack" if i % 2 else "defence", ply=i, action=m)
                for i, m in enumerate(prefix + [last], 1)
            ]

        def settlement(stars):
            return dict(termination="terminal", payout=dict(stars=stars, honor=1), plies=3)

        fork = dict(
            probe=cfg["attack_probes"][0],
            moves=trace(self.after, alternative),
            settlement=settlement(self.payout),
        )
        return [
            dict(
                raid=1,
                audit=dict(
                    moves=dict(candidate=trace(self.before, "left")),
                    candidate=settlement(0),
                    reference=settlement(0),
                    attacker_replacements=[fork],
                ),
            )
        ]

    def test_strict_branch_is_consumed_and_ties_are_skipped(self):
        self.job.update(
            attack="parent", attack_sha256="a" * 64, defence_sha256="b" * 64, layout_digest="c" * 64
        )
        row = run(self.job, self.arena, plies=[3])
        for name in ("attack", "attack_sha256", "defence_sha256", "layout_digest"):
            self.assertEqual(row[name], self.job[name])
        (pair,) = branch_examples(row, Counter(), {}, controlled=True)
        self.assertEqual(pair[0][pair[1], 0], 2)
        self.payout = 0
        row = run(self.job, self.arena, plies=[3])
        self.assertEqual(branch_examples(row, Counter(), {}, controlled=True), [])

    def test_force_finish_if_available(self):
        self.exit = True
        row = run(self.job, self.arena, plies=[3], compare_finish=True)
        self.assertIn("ply3-action0", row["attack_trajectories"])

    def test_different_prefix_and_closed_test_rejected(self):
        self.after = ["one", "changed"]
        with self.assertRaisesRegex(ValueError, "prefix"):
            run(self.job, self.arena, plies=[3])
        with self.assertRaisesRegex(ValueError, "Closed"):
            run(self.job | dict(split="test"), self.arena, plies=[3])
        with self.assertRaises(ValueError):
            run(self.job, self.arena, plies=[2])
