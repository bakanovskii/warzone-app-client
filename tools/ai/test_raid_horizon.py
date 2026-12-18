import unittest

from raid_horizon import sample_frames, select_reply, teacher_replies
from train_raid_line_value import examples


def frames(n):
    return [
        dict(
            reply=i,
            stock=1,
            played=1,
            legal=2,
            inputs=[0.0] * 135,
            attack_inputs=[0.0] * 129 + [1.0] + [0.0] * 5,
            attack_prediction=[0.9 if i < 177 else 0.1, 0.0, 0.0, 0.0],
        )
        for i in range(1, n + 1)
    ]


class TestHorizon(unittest.TestCase):
    def test_swing(self):
        raw = frames(480)
        for i in teacher_replies(11):
            raw[i - 1]["search_target"] = {}
        s = sample_frames(raw, 12)
        self.assertEqual(len(s), 32)
        self.assertEqual(len([f for f in s if "search_target" in f]), 6)
        self.assertEqual(select_reply(s, 1, 1)["reply"], 177)
        self.assertGreater(select_reply(s, 2, 1)["reply"], 240)
        self.assertEqual(s[-1]["reply"], 480)
        g = dict(
            frames=s,
            sampled_replies=[f["reply"] for f in s],
            plies=960,
            stop="terminal",
            payout=dict(stars=2),
            attack="a",
            model="m",
            family="f",
            digest="d",
        )
        self.assertEqual(examples([g])[2]["positions"], 64)
        with self.assertRaises(ValueError):
            examples([dict(g, plies=900)])
        with self.assertRaises(ValueError):
            examples([dict(g, sampled_replies=[1] * 32)])

    def test_pre_star_swing_preserves_fallback_exclusions_and_late_probe(self):
        raw = frames(40)
        for f in raw[2:]:
            f["inputs"][119] = 1 / 3
        raw[33]["swing"] = True
        self.assertEqual(select_reply(raw, 1, 1)["reply"], 34)
        self.assertEqual(select_reply(raw, 1, 1, exclude=[1], prefer_pre_star=True)["reply"], 2)
        self.assertEqual(select_reply(raw[2:], 1, 1, prefer_pre_star=True)["reply"], 34)
        self.assertEqual(select_reply(raw, 2, 1, prefer_pre_star=True), select_reply(raw, 2, 1))
        raw[0]["inputs"] = [0.0] * 119
        with self.assertRaises(ValueError):
            select_reply(raw, 1, 1, prefer_pre_star=True)

    def test_prefix(self):
        raw = frames(140)
        s = sample_frames(raw, 1)
        fork = sample_frames(raw, 1, fork=True)
        self.assertEqual(fork[0]["prefix"], s[-1]["prefix"])
        raw[67]["played"] = 0
        self.assertNotEqual(sample_frames(raw, 1, fork=True)[0]["prefix"], s[-1]["prefix"])
        with self.assertRaises(ValueError):
            sample_frames(raw, 1)
        self.assertEqual(len(sample_frames(frames(1), 1)), 1)
        self.assertEqual(sample_frames([], 1), [])
        with self.assertRaises(ValueError):
            sample_frames(frames(481), 1)
