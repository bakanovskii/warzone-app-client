"""Regressions for win-changing and loss-severity contrasts at the same fork."""

import unittest

from raid_defence_pairs import extract, training_mass


def branch(move, stars):
    frame = dict(
        reply=2,
        attack=0,
        stock=0,
        legal=4,
        inputs=[0] * 135,
        played=move,
        policy_inputs=[move] + [0] * 104,
        attack_inputs=[move] + [0] * 128 + [1] + [0] * 5,
    )
    result = dict(
        stars=stars,
        stop="repetition" if stars is None else "terminal",
        payout=None if stars is None else dict(stars=stars),
    )
    return frame, result


def compare(*branches):
    return extract([("layout", branches)])


class DefencePairsTests(unittest.TestCase):
    def test_defence_prefers_zero_then_fewer_attack_stars(self):
        zero = branch(2, 0)
        zero[1]["current_stars"] = 3
        data, c = compare(branch(0, 3), zero, branch(1, 1), branch(3, None))
        self.assertEqual((c["settled"], c["unfinished"], c["win"], c["stars"]), (3, 3, 2, 1))
        for kind in ("policy", "value"):
            self.assertEqual(sorted((a[0], b[0]) for _, a, b in data[kind]), [(2, 0), (2, 1)])
            self.assertEqual([(a[0], b[0]) for _, a, b in data[kind + "_stars"]], [(1, 0)])

    def test_no_afterstate_and_float32_alias(self):
        a, b = branch(0, 2), branch(1, 1)
        del a[0]["attack_inputs"]
        data, c = compare(a, b)
        self.assertEqual(len(data["policy_stars"]), 1)
        self.assertEqual(c["no_afterstate"], 1)
        self.assertFalse(data["value_stars"])
        a[0]["policy_inputs"][0] = 1 + 1e-12
        data, c = compare(a, b)
        self.assertFalse(any(data.values()))
        self.assertEqual(c["policy_aliased"], 1)
        self.assertEqual(compare(branch(0, 2), branch(1, 2))[1]["ties"], 1)

    def test_only_shared_forks_and_official_results(self):
        a, b = branch(0, 0), branch(1, 2)
        for change in (
            dict(payout=None),
            dict(payout=dict(stars=1)),
            dict(stop="turn_limit"),
            dict(settled_at_stop=True),
            dict(stars=True),
            dict(payout=dict(stars=True)),
        ):
            with self.assertRaises(ValueError):
                compare(a, (b[0], b[1] | change))
        for change in (
            dict(attack=1),
            dict(reply=3),
            dict(inputs=[]),
            dict(played=0),
            dict(attack_inputs=[0] * 135),
            dict(policy_inputs=[1] * 105),
        ):
            with self.assertRaises(ValueError):
                compare(a, (b[0] | change, b[1]))

    def test_extra_losses_do_not_dilute_win_supervision(self):
        one = ("a", [], [])
        two = ("b", [], [])
        mass = training_mass([one], [one] * 99 + [two])
        self.assertAlmostEqual(mass[0], 0.8)
        self.assertAlmostEqual(sum(mass[1:-1]), 0.1)
        self.assertAlmostEqual(mass[-1], 0.1)
        with self.assertRaises(ValueError):
            training_mass([], [one])
