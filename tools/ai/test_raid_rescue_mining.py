import unittest
from dataclasses import replace

from raid_rescue_mining import Miner, Opportunity


def sample(family, key, strong=True):
    return Opportunity(
        family,
        key,
        1 if strong else 3,
        0.9 if strong else 0.05,
        5,
        20,
        (0, 1) if strong else (3, 3),
    )


class MiningTests(unittest.TestCase):
    def setUp(self):
        self.data = [(sample(str(i), f"t{i}", i % 2 == 0), i % 2 == 0) for i in range(10)]
        self.model = Miner.fit(self.data)
        self.options = [sample("new", "a"), sample("new", "b"), sample("other", "c", False)]

    def test_select_independent_of_order_with_cap(self):
        for random in [True, False]:
            a = self.model.select(self.options, 3, seed=50, random_control=random)
            b = self.model.select(self.options[::-1], 3, seed=50, random_control=random)
            self.assertEqual(a, b)
            self.assertEqual(len(a), 2)
            self.assertIn("c", a)
        self.assertNotEqual(self.model.select(self.options, 1, seed=50), ["c"])
        self.assertEqual(self.model.select([], 3, seed=50), [])
        self.assertEqual(self.model.select(self.options, 0, seed=50), [])

    def test_forbid_train_and_malformed_candidates(self):
        for bad in [
            dict(stars=0),
            dict(stars=None),
            dict(family="1"),
            dict(legal=1),
            dict(reply=0),
            dict(sibling_stars=(None,)),
            dict(probability=float("nan")),
        ]:
            with self.subTest(**bad), self.assertRaises(ValueError):
                self.model.select([replace(self.options[0], **bad)], 1, seed=50)
        with self.assertRaises(ValueError):
            self.model.select(self.options * 2, 4, seed=50, random_control=True)
        with self.assertRaises(ValueError):
            self.model.select(self.options, -1, seed=50)

    def test_positive_action_count_cannot_replace_root_label(self):
        with self.assertRaises(ValueError):
            Miner.fit([(o, int(y)) for o, y in self.data])
        with self.assertRaises(ValueError):
            Miner.fit([(o, True) for o, y in self.data])
        with self.assertRaises(ValueError):
            Miner.fit(self.data * 2)
