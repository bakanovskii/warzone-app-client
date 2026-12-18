import copy
import json
import unittest

import torch

if __package__:
    from .raid_plan_feedback import advance, fit, observed_menu, replay_weights
    from .test_raid_confirmed_pairs import frame, trials
else:
    from raid_plan_feedback import advance, fit, observed_menu, replay_weights
    from test_raid_confirmed_pairs import frame, trials


def checkpoint():
    return dict(
        format="warzone-raid-plan-policy-v1",
        hidden=[dict(weights=[1.0] + [0.0] * 160, bias=0.0, output=[1.0])],
        output_bias=[0.0],
    )


def traced():
    offers = [
        dict(action=i, source_index=i, logit=z, inputs=[z] + [0.0] * 160)
        for i, z in ((1, 0.625), (0, 0.75), (2, 0.5))
    ]
    return dict(frame(0), plan=dict(baseline=1, offers=offers))


def build(family, rescue, offered=True):
    stock = traced()
    other = frame(1 if offered else 3)
    legs = trials(2, 0) if rescue else trials(0, 3)
    return observed_menu(family, stock, [(other, legs)])


class PlanFeedbackTests(unittest.TestCase):
    def test_exact_action_join_and_no_invented_preferences(self):
        row = build("a", True)
        self.assertEqual((row["stock"], row["tested"]), (1, [0]))
        self.assertEqual(build("b", False, False)["tested"], [])
        self.assertIsNone(observed_menu("a", traced(), [(frame(1), trials(3, 1))]))
        alternatives = [(frame(1), trials(2, 0)), (frame(2), trials(2, 1))]
        row = observed_menu("a", traced(), iter(alternatives))
        self.assertEqual(row["tested"], [0])
        x = traced()
        x["plan"]["offers"] = []
        self.assertIsNone(observed_menu("a", x, alternatives))

    def test_bad_trace(self):
        for bad in (dict(action=0), dict(source_index=1), dict(inputs=[0]), dict(logit=5)):
            stock = traced()
            stock["plan"]["offers"][2].update(bad)
            with self.assertRaises(ValueError):
                observed_menu("a", stock, [(frame(1), trials(2, 0))])

    def test_both_classes_required_only_in_training(self):
        rows = [build("a", True), build("b", False)]
        tune = [build("v", True, False)]
        checkpoint_a = checkpoint()
        old = copy.deepcopy(checkpoint_a)
        rows[1]["inputs"][0, 1] = 1.0
        fitted, result = fit(checkpoint_a, rows, tune, device="cpu", steps=2)
        self.assertEqual(old, checkpoint_a)
        self.assertNotEqual(fitted, old)
        self.assertEqual(result["train"]["hold_offered"], 1)
        self.assertEqual(result["tune"]["rescue_offered"], 0)
        self.assertGreater(fitted["hidden"][0]["weights"][0], 0)
        self.assertLess(fitted["hidden"][0]["weights"][1], 0)
        other = [build("c", False)]
        changed, _ = fit(checkpoint_a, rows, other, device="cpu", steps=2)
        self.assertEqual(changed, fitted)
        for train, held in ((rows, rows), (rows[:1], other)):
            with self.assertRaises(ValueError):
                fit(checkpoint_a, train, held, device="cpu", steps=2)
        rows[0]["logits"][0] += 0.2
        with self.assertRaises(ValueError):
            fit(checkpoint_a, rows, other, device="cpu", steps=2)


def pair(i, kind="rescue", gen=1):
    return dict(
        family=f"family{i}",
        root=f"root{i}",
        positive=0,
        negative=1,
        kind=kind,
        round=gen,
        x=[[0.5, 1.0] + [0.0] * 159, [0.625] + [0.0] * 160],
    )


class PlanUpdateTests(unittest.TestCase):
    def step(self, train, generation=1, state=None, **kwargs):
        return advance(
            checkpoint(),
            train,
            generation=generation,
            device="cpu",
            state=state,
            steps=2,
            max_family_weight=0.5,
            **kwargs,
        )

    def test_replay_bound_for_singleton_multiple_labels_and_duplicates(self):
        rows = [pair(i, "hold" if i % 2 else "rescue", 0) for i in range(100)]
        rows += [pair(101, "hold", 5), pair(101, "stars", 5), pair(101, "rescue", 5)]
        weights = replay_weights(rows, 5)
        self.assertAlmostEqual(weights.sum(), 1.0)
        self.assertLessEqual(weights[-3:].sum(), 0.0200000001)
        self.assertAlmostEqual(weights[-3:].sum(), 0.02)
        self.assertIsNone(replay_weights(rows[:4], 5))

    def test_json_restore_and_corruption(self):
        rows = [pair(1), pair(2, "hold")]
        child, state, stats = self.step(rows)
        self.assertTrue(stats["updated"])
        self.assertNotEqual(child, checkpoint())
        rows.append(pair(3, "rescue", 2))
        new, memory, stats = self.step(rows, 2, state)
        self.assertEqual((stats["steps"], memory["steps"]), (4, 4))
        self.assertNotEqual(child, new)
        self.assertEqual(self.step(rows, 2, json.loads(json.dumps(state))), (new, memory, stats))
        self.assertNotEqual(self.step(rows, 2)[0], new)
        bad = copy.deepcopy(state)
        bad["moments"][0]["exp_avg"][0][0] = 42
        with self.assertRaises(ValueError):
            self.step(rows, 2, bad)
        with self.assertRaises(ValueError):
            self.step(rows, 2, state, lr=0.2)
        with self.assertRaises(ValueError):
            self.step(rows[::-1], 2, state)
        with self.assertRaises(ValueError):
            self.step(rows, 2, state, held_out={"family1"})

    def test_skip_empty_or_stars_only_generation_preserves_moments(self):
        rows = [pair(1), pair(2, "hold")]
        _, state, _ = self.step(rows)
        for next_rows in (rows, rows + [pair(3, "stars", 2)]):
            _, next_state, stats = self.step(next_rows, 2, state)
            self.assertFalse(stats["updated"])
            for k in ("steps", "moments", "model"):
                self.assertEqual(next_state[k], state[k])
        rows.append(pair(3, "rescue", 3))
        self.assertEqual(
            self.step(rows, 3, state)[0], self.step(rows, 3, self.step(rows[:2], 2, state)[1])[0]
        )
        self.assertFalse(self.step([pair(1, "hold", 0), pair(2, "rescue", 0)])[2]["updated"])

    def test_input_validation(self):
        for bad in (
            dict(positive=1),
            dict(round=2),
            dict(root=""),
            dict(split="valid"),
            dict(x=[[0.1]]),
        ):
            with self.assertRaises(ValueError):
                self.step([dict(pair(1), **bad)])
        with self.assertRaises(ValueError):
            self.step([pair(1)] * 2)


if __name__ == "__main__":
    torch.set_num_threads(1)
    unittest.main()
