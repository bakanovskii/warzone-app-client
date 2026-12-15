import json
import unittest
from copy import deepcopy

import torch
from raid_transfer import KEYS, evaluate
from train_raid_star_self_play import ENTITY_FINISH, training_head


def policy(direction):
    return dict(
        format=ENTITY_FINISH,
        hidden=[dict(weights=[1.0] + [0.0] * 104, bias=0.0, output=direction)],
    )


def value(direction):
    return dict(
        pvp_head=dict(
            hidden=[
                dict(
                    weights=[1.0] + [0.0] * 118,
                    bias=0.0,
                    output=[direction, -direction, 0, direction],
                )
            ],
            output_bias=[0.0] * 4,
        )
    )


def pair(family, key="policy"):
    a = [1.0] + [0.0] * 104
    if key.startswith("value"):
        a.extend([0.0] * 30)
        a[129] = 1.0
    return (family, a, [-1.0] + a[1:])


class TransferTests(unittest.TestCase):
    def setUp(self):
        self.pairs = {key: [] for key in KEYS}
        self.models = (policy(1.0), value(1.0), policy(-1.0), value(-1.0))

    def test_equal_families_paired_interval_and_ties(self):
        f, a, b = pair("one")
        self.pairs["policy"] = [(f, a, b)] * 100 + [("two", b, a)]
        models = (*self.models[:2], policy(0.0), self.models[3])
        saved = deepcopy(models)
        state = torch.get_rng_state()
        report = evaluate(*models, self.pairs)
        self.assertTrue(torch.equal(state, torch.get_rng_state()))
        self.assertEqual(models, saved)
        s = report["metrics"]["policy"]
        self.assertEqual((s["parent"], s["candidate"], s["delta"]), (0.5, 0.5, 0))
        self.assertEqual(s["families"], 2)
        self.assertEqual(s["delta_ci95"], [-0.5, 0.5])
        self.assertFalse(report["regressed"])
        self.pairs["policy"].reverse()
        self.assertEqual(report, evaluate(*models, self.pairs))

    def test_regression_and_opposite_value_star_order(self):
        rows = {k: [pair(str(i), k) for i in range(20)] for k in KEYS}
        report = evaluate(*self.models, rows)
        self.assertEqual(report["regressions"], ["policy", "value", "policy_stars"])
        self.assertTrue(report["regressed"])
        self.assertEqual(report["metrics"]["value_stars"]["delta"], 1)
        self.assertEqual(report["metrics"]["value"]["delta_ci95"], [-1.0, -1.0])
        self.assertEqual(json.loads(json.dumps(report, allow_nan=False)), report)

    def test_old_head_extension_and_objective_inputs(self):
        candidate = value(1.0)
        objective = candidate["pvp_objective_head"] = training_head(candidate, True)
        objective["hidden"][0]["weights"][134] = 1.0
        f, a, b = pair("fresh", "value")
        b[0] = 1.0
        b[134] = 2.0
        self.pairs["value"] = [(f, a, b)]
        report = evaluate(*self.models[:3], candidate, self.pairs)
        self.assertEqual(report["metrics"]["value"]["parent"], 0.5)
        self.assertEqual(report["metrics"]["value"]["candidate"], 0)
        self.assertFalse(report["regressed"])

    def test_missing_and_sparse_do_not_block(self):
        for size in (0, 1, 4):
            self.pairs["policy"] = [pair(str(i)) for i in range(size)] * 50
            report = evaluate(*self.models, self.pairs)
            self.assertFalse(report["regressed"])
            self.assertIsNone(report["metrics"]["value"]["delta"])
            if size < 2:
                self.assertIsNone(report["metrics"]["policy"]["delta_ci95"])
            json.dumps(report, allow_nan=False)

    def test_leakage_and_invalid_records(self):
        self.pairs["value_stars"] = [pair("previous", "value")]
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            evaluate(*self.models, self.pairs, excluded={"previous"})
        self.pairs["value_stars"][0][1][129] = 0.0
        with self.assertRaises(ValueError):
            evaluate(*self.models, self.pairs)
        self.pairs["value_stars"] = []
        self.pairs["policy"] = [pair("fresh")]
        with self.assertRaisesRegex(ValueError, "Non-finite"):
            evaluate(*self.models[:2], policy(float("nan")), self.models[3], self.pairs)
        with self.assertRaisesRegex(ValueError, "four"):
            evaluate(*self.models, {})
