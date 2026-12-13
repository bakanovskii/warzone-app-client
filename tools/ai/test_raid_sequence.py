import unittest

from collect_raid_sequence import run


class SequenceTests(unittest.TestCase):
    def setUp(self):
        self.job = dict(policy="s", split="train", replies=[1, 2])
        self.moves = [
            dict(ply=i, action=f"old{i}", side="attack" if i % 2 else "defence")
            for i in range(1, 5)
        ]
        self.calls = []
        self.end = False
        self.tamper = False
        self.budget = 2

    def arena(self, limit, requests):
        (req,) = requests
        self.calls.append(limit)
        if "counterplay" in req:
            info = req["counterplay"]
            ply = info["replacement"]["ply"]
            if ply == 4:
                self.assertEqual(info["attack_prefix"], ["old1", "reaction"])
                self.assertEqual(info["defence_prefix"][0]["action"], "new2")
                self.assertTrue(info["defence_prefix"][0]["history_choice"])
            return [
                dict(
                    counterplay=dict(
                        ply=ply,
                        selected=f"old{ply}",
                        reference="stock",
                        mix_action=f"new{ply}",
                        eligible=True,
                        budget_before=3 if ply == 2 else self.budget,
                        offers=[
                            dict(probe=dict(ply=ply, action=a))
                            for a in ("stock", "other", f"new{ply}")
                        ],
                    )
                )
            ]
        control = dict(payout=dict(stars=2), termination="terminal")
        result = dict(candidate=control, reference=control, moves=dict(candidate=self.moves))
        if "sequence" in req["audit"]:
            steps = req["audit"]["sequence"]
            moves = [dict(m) for m in self.moves]
            moves[2]["action"] = "reaction"
            for step in steps:
                moves[step["ply"] - 1]["action"] = step["action"]
            if len(steps) == 1:
                outcome = dict(payout=None, termination="turn_limit")
                if self.end:
                    moves = moves[:2]
            else:
                outcome = dict(payout=dict(stars=0), termination="terminal")
                if self.tamper:
                    moves[2]["action"] = "drift"
            result.update(sequence=dict(moves=moves, settlement=outcome))
        return [dict(audit=result)]

    def test_follow_actual_response_with_censored_single(self):
        result = run(self.job, self.arena)
        self.assertEqual(result["y"], [2, None, 0])
        self.assertEqual(result["status"], "ok")
        self.assertEqual(self.calls, [48, 54, 640, 54, 640])

    def test_ended_does_not_resample(self):
        self.end = True
        result = run(self.job, self.arena)
        self.assertEqual(result["status"], "second_ended")
        self.assertEqual(result["y"], [2, None])

    def test_bad_sequence(self):
        for changes in (dict(replies=[2, 2]), dict(replies=[1, 321]), dict(split="valid")):
            with self.assertRaises(ValueError):
                run(self.job | changes, self.arena)
        self.assertFalse(self.calls)
        self.tamper = True
        with self.assertRaisesRegex(ValueError, "Unverified"):
            run(self.job, self.arena)
        self.budget = 3
        with self.assertRaisesRegex(ValueError, "charge"):
            run(self.job, self.arena)
