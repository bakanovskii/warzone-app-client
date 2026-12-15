"""Regression checks for the native raid training records."""

import unittest
from copy import deepcopy

from train_raid_policy_pairs import fit_pairs
from train_raid_star_self_play import fit, fit_value_steps, samples, training_head


class RaidTrainingTests(unittest.TestCase):
    def setUp(self):
        self.row = {
            "raid": 1,
            "termination": "repetition",
            "plies": 20,
            "payout": None,
            "samples": [
                {
                    "side": "attack",
                    "finish_index": 1,
                    "actions": [[2, [1.0, 1.0] + [0.0] * 102], [4, [1.0, 1.0] + [0.0] * 102]],
                    "value": [0.0] * 119,
                    "zero_inclusion": 1,
                }
            ],
            "continuation": {"termination": "terminal", "plies": 29, "payout": {"stars": 2}},
        }

    def test_only_opted_in_value_targets_change(self):
        (before,) = samples(self.row)
        (after,) = samples(self.row, use_continuations=True)
        self.assertEqual((before[4], after[4]), (-1, 2))
        for i in (0, 1, 3):
            self.assertTrue((before[i] == after[i]).all())
        self.assertIsNone(self.row["payout"])

    def test_unresolved_continuation_does_not_use_available_payout(self):
        self.row["continuation"].update(
            termination="turn_limit", payout=None, available_payout={"stars": 1}
        )
        self.assertEqual(next(samples(self.row, use_continuations=True))[4], -1)

    def test_cleanup_requires_continuation_and_only_labels_on_opt_in(self):
        self.row.update(termination="cleanup", available_payout={"stars": 1})
        self.assertEqual(next(samples(self.row))[4], -1)
        self.assertEqual(list(samples(self.row, settled_choices=True)), [])
        self.assertEqual(
            next(samples(self.row, use_continuations=True, settled_choices=True))[4], 2
        )
        for enabled in (False, True):
            with self.assertRaises(ValueError):
                list(samples(self.row | {"payout": {"stars": 1}}, use_continuations=enabled))
            for bad in (None, {}, [], {"plies": 2}):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    list(samples(self.row | {"continuation": bad}, use_continuations=enabled))
        del self.row["continuation"]
        with self.assertRaises(ValueError):
            list(samples(self.row))

    def test_objective_requires_exact_native_features(self):
        pos = self.row["samples"][0]
        with self.assertRaisesRegex(ValueError, "objective"):
            list(samples(self.row, objective_value=True))
        for bad in ([0] * 15, [0] * 17, [None] * 16, [True] * 16, [float("nan")] * 16):
            pos["objective"] = bad
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "objective"):
                list(samples(self.row, objective_value=True))
        pos["objective"] = list(range(16))
        self.assertEqual(next(samples(self.row))[3].shape, (119,))
        self.assertEqual(
            next(samples(self.row, objective_value=True))[3].tolist(),
            pos["value"] + pos["objective"],
        )

    def test_objective_warm_start_and_resume_preserve_base(self):
        policy = {"hidden": [{"weights": [0.1] * 104, "bias": 0.1, "output": 1.0}]}
        base = {
            "hidden": [{"weights": [0.1] * 119, "bias": 0.1, "output": [0.1, 0.0, 0.0, 0.0]}],
            "output_bias": [0.0] * 4,
        }
        value = {"pvp_head": deepcopy(base)}
        initial = training_head(value, True)
        self.assertTrue(initial["standalone"])
        self.assertEqual(initial["hidden"][0]["weights"], [0.1] * 119 + [0.0] * 16)
        self.assertEqual(initial["hidden"][0]["output"], base["hidden"][0]["output"])
        self.assertEqual(initial["output_bias"], base["output_bias"])
        self.row["samples"][0]["objective"] = [1.0] * 16
        data = list(samples(self.row, use_continuations=True, objective_value=True))
        fit(policy, value, data, 1, 48, "cpu", objective_value=True)
        first = deepcopy(value["pvp_objective_head"])
        self.assertNotEqual(first["hidden"][0]["weights"][-16:], [0.0] * 16)
        fit(policy, value, data, 1, 48, "cpu", objective_value=True)
        self.assertNotEqual(first, value["pvp_objective_head"])
        self.assertEqual(value["pvp_head"], base)
        with self.assertRaisesRegex(ValueError, "--objective-value"):
            fit(policy, value, data, 1, 48, "cpu")
        for invalid in (
            {"standalone": False},
            {"side": "defence"},
            {"shared_across_turns": True},
            {"spatial": [{}]},
            {"hidden": base["hidden"]},
        ):
            value["pvp_objective_head"] = first | invalid
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, "standalone"):
                fit(policy, value, data, 1, 48, "cpu", objective_value=True)

    def test_fixed_value_steps_are_invariant_to_repeated_identical_turns_in_one_game(self):
        base = {
            "hidden": [{"weights": [0.1] * 119, "bias": 0.1, "output": [0.1, 0.0, 0.0, 0.0]}],
            "output_bias": [0.0] * 4,
        }
        self.row["samples"][0]["objective"] = [1.0] * 16
        x = next(samples(self.row, use_continuations=True, objective_value=True))[3]

        def update(size, steps):
            value = {"pvp_head": deepcopy(base)}
            seen = fit_value_steps(
                value, [[(x, 0)] * size, [(x, 3)]], steps, 48, "cpu", objective_value=True
            )
            self.assertEqual(seen, 2)
            self.assertEqual(value["pvp_head"], base)
            return value["pvp_objective_head"]

        self.assertEqual(update(1, 2), update(50, 2))
        self.assertNotEqual(update(1, 2), update(1, 1))
        with self.assertRaises(ValueError):
            fit_value_steps({}, [], 1, 48, "cpu")

    def test_invalid_continuations_are_rejected(self):
        for invalid in ({"plies": 19}, {"termination": "repetition"}, {"payout": None}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                row = self.row | {"continuation": self.row["continuation"] | invalid}
                list(samples(row, use_continuations=True))
        self.row.update(termination="terminal", payout={"stars": 0})
        with self.assertRaises(ValueError):
            list(samples(self.row, use_continuations=True))

    def test_repetition_rescue_never_teaches_the_loop(self):
        self.row.pop("continuation")
        self.row.update(termination="terminal", payout={"stars": 1})
        rescued = dict(self.row["samples"][0], repetition_rescue=True)
        self.row["samples"].append(rescued)
        for settled in (False, True):
            (kept,) = samples(self.row, settled_choices=settled)
            self.assertEqual(kept[4:], (1, 1.0))
        self.row["samples"] = [rescued]
        self.assertEqual(list(samples(self.row)), [])

    def test_settled_choices_normalizes_after_removing_single_actions(self):
        pos = self.row["samples"][0]
        self.row["samples"].append(dict(pos, actions=pos["actions"][:1], finish_index=None))
        self.assertEqual(list(samples(self.row, settled_choices=True)), [])
        (kept,) = samples(self.row, use_continuations=True, settled_choices=True)
        self.assertEqual(kept[4:], (2, 1.0))
        self.assertEqual(len(list(samples(self.row))), 2)
        self.row["samples"].pop(0)
        self.assertEqual(list(samples(self.row, use_continuations=True, settled_choices=True)), [])

    def test_scripted_opponent_cannot_teach_attacking_moves(self):
        self.row["opponent"] = {"strategy": "garrison_attack"}
        with self.assertRaises(ValueError):
            list(samples(self.row))
        self.row["samples"][0].update(side="defence", finish_index=None)
        self.assertEqual(len(list(samples(self.row))), 1)

    def test_independent_clipping_isolates_the_policy_update(self):
        pos = self.row["samples"][0]
        pos["value"] = [5.0] * 119
        pos["actions"][1][1][2] = 1.0

        def update(stars):
            policy = {"hidden": [{"weights": [0.1] * 104, "bias": 0.1, "output": 1.0}]}
            head = {
                "hidden": [{"weights": [0.1] * 119, "bias": 0.0, "output": [0.1, 0.0, 0.0, 0.0]}],
                "output_bias": [0.0] * 4,
            }
            self.row["continuation"]["payout"]["stars"] = stars
            data = list(samples(self.row, use_continuations=True))
            fit(policy, {"pvp_head": head}, data, 3, 48, "cpu", independent_clipping=True)
            return policy, head

        first, a = update(0)
        second, b = update(3)
        self.assertNotEqual(a, b)
        self.assertEqual(first, second)

    def test_finish_marker_survives_upgrade_and_is_checked_on_reload(self):
        features = next(samples(self.row, separate_finish=True))[0]
        self.assertEqual(features[:, -1].tolist(), [0, 1])
        pos = self.row["samples"][0]
        for action, x in zip(pos["actions"], features.tolist(), strict=True):
            action[1] = x
        self.assertTrue((next(samples(self.row, separate_finish=True))[0] == features).all())
        pos["finish_index"] = 0
        with self.assertRaises(ValueError):
            list(samples(self.row, separate_finish=True))


class PairedPolicyTests(unittest.TestCase):
    def setUp(self):
        self.policy = {
            "format": "warzone-self-play-policy-v10",
            "hidden": [{"weights": [0.0, 0.0, 1.0] + [0.0] * 102, "bias": 0.0, "output": 0.0}],
        }
        self.rows = [
            {
                "family": str(i),
                "split": "valid" if i == 5 else "train",
                "window": "precontact-plans",
                "anchor": [0.0, 1.0] + [0.0] * 103,
                "choices": [{"x": [0.0, 0.0, 1.0] + [0.0] * 102, "games": [[1, 1, 0, 0.2]] * 2}],
            }
            for i in range(6)
        ]

    def test_validation_cannot_change_selection(self):
        first, scores, _ = fit_pairs(self.policy, self.rows, "cpu")
        self.rows[-1]["choices"][0]["games"] = [[-1, -1, 0, -0.2]] * 2
        second, other, _ = fit_pairs(self.policy, self.rows, "cpu")
        self.assertEqual(self.policy["hidden"][0]["output"], 0.0)
        self.assertGreater(first["hidden"][0]["output"], 0.0)
        self.assertEqual(first, second)
        self.assertEqual(scores["winner"], other["winner"])
        self.assertNotEqual(scores["validation"], other["validation"])

    def test_compact_plan_preserves_the_native_output_shape(self):
        plan = {
            "format": "warzone-raid-plan-policy-v1",
            "output_bias": [0.2],
            "hidden": [{"weights": [0.0] * 160 + [1.0], "bias": 0.0, "output": [0.0]}],
        }
        for row in self.rows:
            row["anchor"] = [0.0] * 161
            row["choices"][0]["x"] = [0.0] * 160 + [0.25]
        result, _, _ = fit_pairs(plan, self.rows, "cpu")
        self.assertEqual(result["output_bias"], plan["output_bias"])
        self.assertGreater(result["hidden"][0]["output"][0], 0.0)
        with self.assertRaises(ValueError):
            fit_pairs(self.policy, self.rows, "cpu")

    def test_unchanged_decisions_do_not_count_as_gains(self):
        self.policy["hidden"][0]["output"] = 1.0
        result, summary, _ = fit_pairs(self.policy, self.rows, "cpu")
        self.assertEqual(result, self.policy)
        self.assertIsNone(summary["winner"])
        self.assertEqual(summary["changed_train"], 0)
        self.assertEqual(summary["changed_valid"], 0)
        self.assertEqual(summary["folds"], summary["baseline"])

    def test_shared_family_is_rejected(self):
        self.rows[-1]["family"] = self.rows[0]["family"]
        with self.assertRaises(ValueError):
            fit_pairs(self.policy, self.rows, "cpu")


if __name__ == "__main__":
    unittest.main()
